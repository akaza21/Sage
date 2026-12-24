use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RequiredText, SageServerRequestId},
    intent::CapabilitySnapshotV1,
    session_config::{ConfigIntent, SessionConfig},
};

use crate::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterOptionalEgress,
        AdapterRuntimeError, EgressResolution, EgressToken, HarnessAdapter, HarnessTurnAuthority,
        RefusalDetail, ResourceMapper,
    },
    background_terminals::TerminalAction,
    command_list::CommandState,
    goal::{GoalAction, GoalState, NativeRead, NativeRpcReply},
    host::PumpIntent,
    prompt::Prompt,
    title_admission::ForegroundLease,
    transport::{CommandWirePath, Frame, StructuralError},
};

type InterceptIngestFn<A> = Box<
    dyn FnMut(&mut A, &Frame, &dyn ResourceMapper) -> Result<AdapterBatch, AdapterRuntimeError>
        + Send,
>;

pub struct InterceptingAdapter<A> {
    pub inner: A,
    on_ingest: InterceptIngestFn<A>,
}

impl<A> InterceptingAdapter<A> {
    pub fn new(
        inner: A,
        on_ingest: impl FnMut(
            &mut A,
            &Frame,
            &dyn ResourceMapper,
        ) -> Result<AdapterBatch, AdapterRuntimeError>
        + Send
        + 'static,
    ) -> Self {
        Self {
            inner,
            on_ingest: Box::new(on_ingest),
        }
    }
}

impl<A: HarnessAdapter> HarnessAdapter for InterceptingAdapter<A> {
    fn command_catalog_path(&self, frame: &Frame) -> CommandWirePath {
        self.inner.command_catalog_path(frame)
    }
    fn decode_ingress(&self, frame: &Frame) -> Result<serde_json::Value, StructuralError> {
        self.inner.decode_ingress(frame)
    }
    fn validate_ingress(&self, frame: &Frame) -> Result<(), StructuralError> {
        self.inner.validate_ingress(frame)
    }
    fn foreground_turn(&self) -> Option<ForegroundLease> {
        self.inner.foreground_turn()
    }
    fn set_title_model_override(&mut self, model_id: Option<String>) {
        self.inner.set_title_model_override(model_id);
    }
    fn title_started(&mut self, intent: &PumpIntent) {
        self.inner.title_started(intent);
    }
    fn title_completed(&mut self, intent: &PumpIntent) {
        self.inner.title_completed(intent);
    }
    fn start_title(&mut self, input: &str) -> Result<(), AdapterRuntimeError> {
        self.inner.start_title(input)
    }
    fn poll_title(&mut self) -> Option<AdapterEgress> {
        self.inner.poll_title()
    }
    fn cancel_title(&mut self) {
        self.inner.cancel_title();
    }
    fn title_pending(&self) -> bool {
        self.inner.title_pending()
    }
    fn title_poll_after(&self) -> Option<std::time::Duration> {
        self.inner.title_poll_after()
    }
    fn title_requires_teardown(&self) -> bool {
        self.inner.title_requires_teardown()
    }
    fn take_title_result(&mut self) -> Option<Option<String>> {
        self.inner.take_title_result()
    }
    fn receive_command_update(&mut self, frame: &Frame) -> Result<(), AdapterRuntimeError> {
        self.inner.receive_command_update(frame)
    }
    fn discover_commands(&mut self) -> AdapterOptionalEgress {
        self.inner.discover_commands()
    }
    fn refresh_commands(&mut self) -> AdapterOptionalEgress {
        self.inner.refresh_commands()
    }
    fn available_commands(&self) -> std::sync::Arc<CommandState> {
        self.inner.available_commands()
    }
    fn mcp_revision(&self) -> u64 {
        self.inner.mcp_revision()
    }
    fn model_config_hydration(&mut self) -> AdapterOptionalEgress {
        self.inner.model_config_hydration()
    }
    fn finish_model_config_hydration(&mut self) {
        self.inner.finish_model_config_hydration();
    }
    fn config_hydrating(&self) -> bool {
        self.inner.config_hydrating()
    }
    fn provisional_turn_pending(&self) -> bool {
        self.inner.provisional_turn_pending()
    }
    fn defer_cancel(&mut self) -> bool {
        self.inner.defer_cancel()
    }
    fn cancel_unfinished(&self) -> bool {
        self.inner.cancel_unfinished()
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
    fn goal_get(&mut self) -> AdapterOptionalEgress {
        self.inner.goal_get()
    }
    fn goal_state(&self) -> Option<&GoalState> {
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
    fn native_read(&mut self, read: &NativeRead) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.native_read(read)
    }
    fn fork_session(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.fork_session()
    }
    fn release_fork(
        &mut self,
        fork: &sage_acp_protocol::intent::ExternalId,
        committed: bool,
    ) -> AdapterOptionalEgress {
        self.inner.release_fork(fork, committed)
    }
    fn defer_fork_release(
        &mut self,
        fork: &sage_acp_protocol::intent::ExternalId,
        committed: bool,
    ) -> bool {
        self.inner.defer_fork_release(fork, committed)
    }
    fn deferred_fork_release(&mut self) -> AdapterOptionalEgress {
        self.inner.deferred_fork_release()
    }
    fn frames_repeat_terminal(&self, frames: &[Frame], resources: &dyn ResourceMapper) -> bool {
        self.inner.frames_repeat_terminal(frames, resources)
    }
    fn envelope_spec(&self) -> crate::transport::EnvelopeSpec {
        self.inner.envelope_spec()
    }
    fn accept_oversized_response(
        &mut self,
        id: &crate::transport::EnvelopeId,
    ) -> crate::OversizedResponseOutcome {
        self.inner.accept_oversized_response(id)
    }
    fn accept_oversized_request(
        &mut self,
        envelope: &crate::transport::ScannedEnvelope,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.inner.accept_oversized_request(envelope)
    }
    fn oversize_notification(
        &mut self,
        method: Option<crate::transport::BoundedMethodTag>,
        bytes: u64,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.inner.oversize_notification(method, bytes)
    }
    fn downgrade_reply(
        &mut self,
        frame: &crate::OutboundFrame,
        token: &EgressToken,
    ) -> Option<AdapterEgress> {
        self.inner.downgrade_reply(frame, token)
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
    fn take_native_rpc_reply(&mut self) -> Option<NativeRpcReply> {
        self.inner.take_native_rpc_reply()
    }
    fn usage(&self) -> Option<std::sync::Arc<sage_acp_protocol::usage::UsageCell>> {
        self.inner.usage()
    }
    fn read_usage(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.read_usage()
    }
    fn abandon_passive_read(&mut self) {
        self.inner.abandon_passive_read();
    }
    fn background_terminals(
        &mut self,
        action: &TerminalAction,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.background_terminals(action)
    }
    fn prepare_goal_command(&mut self, action: &GoalAction) -> Result<bool, AdapterRuntimeError> {
        self.inner.prepare_goal_command(action)
    }
    fn mutate_goal(&mut self, action: GoalAction) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.mutate_goal(action)
    }
    fn session_config(&self) -> Option<SessionConfig> {
        self.inner.session_config()
    }
    fn refusal_detail(&self) -> Option<RefusalDetail> {
        self.inner.refusal_detail()
    }
    fn prompt_refusal(&self, prompt: &Prompt, access: SessionAccessMode) -> Option<&'static str> {
        self.inner.prompt_refusal(prompt, access)
    }
    fn config_pending(&self) -> bool {
        self.inner.config_pending()
    }
    fn configure(&mut self, intent: &ConfigIntent) -> AdapterOptionalEgress {
        self.inner.configure(intent)
    }
    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.inner.capabilities()
    }
    fn catalog_capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.inner.catalog_capabilities()
    }
    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.command(command)
    }
    fn cancel_permission(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.inner.cancel_permission(request_id)
    }
    fn frame_rejection_note(&self) -> Option<&'static str> {
        self.inner.frame_rejection_note()
    }
    fn discard_invalid_response(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.inner.discard_invalid_response(frame)
    }
    fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: StructuralError,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.inner.recover_structural_frame(frame, error, resources)
    }
    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        (self.on_ingest)(&mut self.inner, frame, resources)
    }
    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        self.inner.unfinished_replies()
    }
    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.inner.held_batch()
    }
    fn adopt_turn(
        &mut self,
        client_message_id: RequiredText<512>,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.inner.adopt_turn(client_message_id, resources)
    }
    fn harness_turn_mode(&self) -> Option<&'static str> {
        self.inner.harness_turn_mode()
    }
    fn harness_turn_authority(&self) -> Option<HarnessTurnAuthority> {
        self.inner.harness_turn_authority()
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
        self.inner.resolve_egress(token, resolution)
    }
}

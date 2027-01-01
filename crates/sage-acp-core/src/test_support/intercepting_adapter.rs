use sage_acp_protocol::{
    contract::{RequiredText, SageServerRequestId},
    intent::CapabilitySnapshotV1,
    session_config::{ConfigIntent, SessionConfig},
};

use crate::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterOptionalEgress,
        AdapterRuntimeError, EgressResolution, EgressToken, HarnessAdapter, HarnessTurnAuthority,
        ResourceMapper,
    },
    command_list::CommandState,
    goal::NativeRpcReply,
    transport::{Frame, StructuralError},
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
    fn set_title_model_override(&mut self, model_id: Option<String>) {
        self.inner.set_title_model_override(model_id);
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
    fn take_title_result(&mut self) -> Option<Option<String>> {
        self.inner.take_title_result()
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
    fn model_config_hydration(&mut self) -> AdapterOptionalEgress {
        self.inner.model_config_hydration()
    }
    fn config_hydrating(&self) -> bool {
        self.inner.config_hydrating()
    }
    fn defer_cancel(&mut self) -> bool {
        self.inner.defer_cancel()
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
    fn native_rpc_pending(&self) -> bool {
        self.inner.native_rpc_pending()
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
    fn envelope_spec(&self) -> crate::transport::EnvelopeSpec {
        self.inner.envelope_spec()
    }
    fn accept_oversized_response(
        &mut self,
        id: &crate::transport::EnvelopeId,
    ) -> crate::OversizedResponseOutcome {
        self.inner.accept_oversized_response(id)
    }
    fn oversize_notification(
        &mut self,
        method: Option<crate::transport::BoundedMethodTag>,
        bytes: u64,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.inner.oversize_notification(method, bytes)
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
    fn turn_id_is_native_target(&self) -> bool {
        self.inner.turn_id_is_native_target()
    }
    fn take_turn_native_target(&mut self) -> Option<sage_acp_protocol::intent::ExternalId> {
        self.inner.take_turn_native_target()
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
    fn session_config(&self) -> Option<SessionConfig> {
        self.inner.session_config()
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
    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.inner.command(command)
    }
    fn cancel_permission(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.inner.cancel_permission(request_id)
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

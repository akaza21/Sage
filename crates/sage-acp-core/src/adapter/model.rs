use super::*;
use sage_acp_protocol::scheduler::RuntimeOwner;

/// Authority needed to adopt work the harness started without a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessTurnAuthority {
    SessionMode(&'static str),
    ApprovedChangeFrom(&'static str),
    /// Only user questions; adoption grants no model or tool authority.
    Questions,
    /// Runs under this access, which the harness keeps from the last prompt
    /// Sage sent; it opens only while the chat allows that access.
    Access(sage_acp_protocol::access_mode::SessionAccessMode),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AdapterIdentity {
    pub binding_digest: [u8; 32],
    pub runtime_epoch: RuntimeEpoch,
    pub session_id: SageAgentSessionId,
    pub external_id: ExternalId,
    pub turn_id: Option<ExternalId>,
    pub turn_client_message_id: Option<RequiredText<512>>,
}

impl AdapterIdentity {
    /// True only for the exact session identity: same binding, epoch, Sage
    /// session and harness session, and no Turn correlation at all.
    pub fn is_exact_session(
        &self,
        binding_digest: &[u8; 32],
        owner: &RuntimeOwner,
        external_session_id: &ExternalId,
    ) -> bool {
        &self.binding_digest == binding_digest
            && self.runtime_epoch == owner.runtime_epoch
            && self.session_id == owner.session_id
            && &self.external_id == external_session_id
            && self.turn_id.is_none()
            && self.turn_client_message_id.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AdapterModel {
    pub id: ModelId,
    pub name: RequiredText<512>,
    pub is_default: bool,
}

impl AdapterModel {
    pub fn actual_bytes(&self) -> Option<usize> {
        self.id.as_str().len().checked_add(self.name.as_str().len())
    }
}

/// Three-way outcome when a harness reports an oversized or structurally dense
/// response carrying a correlation id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OversizedResponseOutcome {
    /// Matched a pending Sage request and settled it as too large.
    Matched,
    /// Unmatched, late, or unaddressable response id: drop and log without teardown.
    Unknown,
    /// Adapter proved a protocol invariant violation: fail closed.
    Violation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AdapterRuntimeError {
    #[error("adapter operation is unavailable or invalid in the current state")]
    Operation,
    #[error("the harness rejected the correlated session configuration mutation")]
    ConfigMutationRejected,
    #[error("the harness rejected the correlated native Goal mutation")]
    GoalMutationRejected,
    #[error("the adapter does not advertise this command")]
    UnsupportedCommand,
    #[error("there is no exact pending permission intent for this decision")]
    PermissionIntent,
    #[error("there is no exact pending request for this later permission decision")]
    LaterPermissionMiss,
    #[error("adapter launch artifact is not admitted")]
    LaunchUnavailable,
    #[error(
        "The harness approval bridge did not initialise or its handshake did not match. No prompt was sent."
    )]
    ApprovalBridgeUnavailable,
    #[error(
        "The pending undo could not be applied; activation stopped and the rewind remains pending."
    )]
    RewindUnavailable,
    #[error("the harness reports that it is not signed in")]
    SignInRequired,
    #[error("the requested harness session could not be found or loaded")]
    SessionNotFound,
    /// The harness took the prompt into a Turn of its own that runs under
    /// access other than the prompt's; it cannot be declined, so the runtime
    /// stops and the prompt's Turn fails.
    #[error("the harness took the prompt into a Turn running under other access")]
    HarnessTurnRefused,
    #[error("adapter frame is invalid")]
    Frame,
    #[error("adapter event batch exceeds its count limit")]
    BatchCount,
    #[error("adapter event batch exceeds its actual-byte limit")]
    BatchBytes,
    #[error("mandatory deny egress failed closed and requires teardown")]
    MandatoryDenyTeardown,
    #[error("harness reply could not be delivered")]
    ReplyUndeliverable,
    #[error("egress resolution does not match the reserved adapter intent")]
    EgressIntent,
}

pub type AdapterOptionalEgress = Result<Option<AdapterEgress>, AdapterRuntimeError>;

pub trait HarnessAdapter {
    /// Only known catalog fields may use the raw catalog ceiling. Bindings with
    /// request/reply protocols must correlate the response before declaring its path.
    fn command_catalog_path(&self, frame: &Frame) -> crate::transport::CommandWirePath {
        crate::transport::CommandWirePath::for_frame(frame.as_bytes())
    }
    fn decode_ingress(
        &self,
        frame: &Frame,
    ) -> Result<serde_json::Value, crate::transport::StructuralError> {
        crate::transport::decode_structure_with_catalog(frame, || self.command_catalog_path(frame))
    }
    fn validate_ingress(&self, frame: &Frame) -> Result<(), crate::transport::StructuralError> {
        self.decode_ingress(frame).map(|_| ())
    }

    fn foreground_turn(&self) -> Option<crate::title_admission::ForegroundLease> {
        None
    }
    fn set_title_model_override(&mut self, _model_id: Option<String>) {}
    fn title_started(&mut self, _intent: &crate::host::PumpIntent) {}
    fn title_completed(&mut self, _intent: &crate::host::PumpIntent) {}
    fn start_title(&mut self, _input: &str) -> Result<(), AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    fn poll_title(&mut self) -> Option<AdapterEgress> {
        None
    }
    fn cancel_title(&mut self) {}
    fn title_pending(&self) -> bool {
        false
    }
    /// How long the driver may sleep before polling title work again.
    fn title_poll_after(&self) -> Option<std::time::Duration> {
        self.title_pending().then_some(crate::TITLE_POLL_INTERVAL)
    }
    /// Failed cleanup requires the existing supervisor to prove process exit.
    fn title_requires_teardown(&self) -> bool {
        false
    }
    /// `Some(None)` is a real, terminal failure. Intentional foreground
    /// cancellation finishes without a result, so the scheduler can defer it.
    fn take_title_result(&mut self) -> Option<Option<String>> {
        None
    }

    fn receive_command_update(&mut self, _frame: &Frame) -> Result<(), AdapterRuntimeError> {
        Ok(())
    }
    fn discover_commands(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        Ok(None)
    }
    /// Re-read the harness catalog; bindings use their existing request accounting.
    fn refresh_commands(&mut self) -> AdapterOptionalEgress {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    fn available_commands(&self) -> std::sync::Arc<crate::command_list::CommandState> {
        crate::command_list::CommandState::unsupported()
    }

    /// Monotonic revision bumped whenever a background MCP refresh completes.
    fn mcp_revision(&self) -> u64 {
        0
    }
    fn model_config_hydration(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        Ok(None)
    }
    fn finish_model_config_hydration(&mut self) {}
    /// The session is still reading what it offers, so config options it
    /// does not report yet may follow.
    fn config_hydrating(&self) -> bool {
        false
    }
    fn provisional_turn_pending(&self) -> bool {
        false
    }
    /// The active Turn is admitted but the harness has not named it, so a
    /// cancel cannot address it yet: hold the cancel and send it once the
    /// Turn binds. False when the harness has nothing to hold it for.
    fn defer_cancel(&mut self) -> bool {
        false
    }
    fn cancel_unfinished(&self) -> bool {
        false
    }
    /// Deadline of retained requests that have not opened a visible card yet.
    fn next_request_deadline(&self) -> Option<std::time::Instant> {
        None
    }
    fn poll_request_deadlines(
        &mut self,
        _resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        Ok(None)
    }
    fn goal_get(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        Ok(None)
    }
    fn goal_state(&self) -> Option<&crate::goal::GoalState> {
        None
    }
    fn goal_pending(&self) -> bool {
        false
    }
    fn native_rpc_pending(&self) -> bool {
        self.goal_pending()
    }
    fn child_read_pending(&self) -> bool {
        false
    }
    fn native_read(
        &mut self,
        _read: &crate::goal::NativeRead,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    /// Harnesses without a characterised fork method fail closed.
    fn fork_session(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    /// `Ok(None)` means the harness holds nothing to release, and the reply is already available.
    fn release_fork(
        &mut self,
        _fork: &sage_acp_protocol::intent::ExternalId,
        _committed: bool,
    ) -> AdapterOptionalEgress {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    /// A Turn is running: remember the release for the next idle moment and
    /// answer the RPC now. False when the harness cannot defer it.
    fn defer_fork_release(
        &mut self,
        _fork: &sage_acp_protocol::intent::ExternalId,
        _committed: bool,
    ) -> bool {
        false
    }
    /// The next deferred fork release, written while the runtime is idle.
    fn deferred_fork_release(&mut self) -> AdapterOptionalEgress {
        Ok(None)
    }
    /// True only when ingesting `frames` in order would read each one as a
    /// repeat of the terminal of the Turn this adapter last finished, and
    /// would leave the adapter unchanged. Harnesses that cannot prove that
    /// answer false.
    fn frames_repeat_terminal(&self, _frames: &[Frame], _resources: &dyn ResourceMapper) -> bool {
        false
    }
    fn envelope_spec(&self) -> crate::transport::EnvelopeSpec {
        crate::transport::EnvelopeSpec::JSON_RPC
    }
    fn accept_oversized_response(
        &mut self,
        _id: &crate::transport::EnvelopeId,
    ) -> OversizedResponseOutcome {
        OversizedResponseOutcome::Unknown
    }
    fn accept_oversized_request(
        &mut self,
        envelope: &crate::transport::ScannedEnvelope,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        super::safe_reply::default_oversized_request_reply(self.envelope_spec(), envelope)
    }
    /// An oversized or dense notification was skipped. Adapters may synthesize
    /// bounded recovery batches (for example when a terminal notification was
    /// oversized) or record dropped-frame telemetry.
    fn oversize_notification(
        &mut self,
        _method: Option<crate::transport::BoundedMethodTag>,
        _bytes: u64,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        Ok(None)
    }
    /// Downgrades a harness reply that exceeded normal reply-lane capacity into
    /// a `<= ERROR_REPLY_MAX_BYTES` error reply for a reserved error slot.
    fn downgrade_reply(
        &mut self,
        frame: &OutboundFrame,
        _token: &EgressToken,
    ) -> Option<AdapterEgress> {
        super::safe_reply::default_downgrade_reply(self.envelope_spec(), frame)
    }
    /// Answers a session control the harness has already carried out
    /// without writing a frame: the answer waits in the native RPC reply.
    /// A control done once, such as an undo whose outcome Sage could not
    /// record, may then be confirmed again.
    fn answered_control(
        &mut self,
        _control: &sage_acp_protocol::session_control::SessionControl,
    ) -> bool {
        false
    }
    fn session_control(
        &mut self,
        _control: &sage_acp_protocol::session_control::SessionControl,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    fn take_native_rpc_reply(&mut self) -> Option<crate::goal::NativeRpcReply> {
        None
    }
    fn usage(&self) -> Option<std::sync::Arc<sage_acp_protocol::usage::UsageCell>> {
        None
    }
    fn read_usage(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    fn abandon_passive_read(&mut self) {}
    fn background_terminals(
        &mut self,
        _action: &crate::background_terminals::TerminalAction,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    /// A command-backed goal uses the normal command-turn admission path.
    /// True means a bounded GoalCommand reply is ready without wire egress.
    fn prepare_goal_command(
        &mut self,
        _action: &crate::goal::GoalAction,
    ) -> Result<bool, AdapterRuntimeError> {
        Ok(false)
    }
    fn mutate_goal(
        &mut self,
        _action: crate::goal::GoalAction,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    fn session_config(&self) -> Option<sage_acp_protocol::session_config::SessionConfig> {
        None
    }
    fn refusal_detail(&self) -> Option<RefusalDetail> {
        None
    }
    /// Why `prompt`, asked under `access`, must not be sent: checked before
    /// its Turn is prepared, so the chat is told and the session runs on.
    fn prompt_refusal(
        &self,
        _prompt: &crate::prompt::Prompt,
        _access: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Option<&'static str> {
        None
    }
    fn config_pending(&self) -> bool {
        false
    }
    fn configure(
        &mut self,
        _intent: &sage_acp_protocol::session_config::ConfigIntent,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    fn capabilities(&self) -> Option<CapabilitySnapshotV1>;
    /// What `capabilities` advertises now that the live command catalog may
    /// have changed. `None` for a harness that derives nothing from its
    /// catalog: its negotiated capabilities never move after initialization.
    fn catalog_capabilities(&self) -> Option<CapabilitySnapshotV1> {
        None
    }
    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError>;
    fn cancel_permission(
        &mut self,
        _request_id: &SageServerRequestId,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    fn frame_rejection_note(&self) -> Option<&'static str> {
        None
    }
    fn discard_invalid_response(
        &mut self,
        _frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        Err(AdapterRuntimeError::Frame)
    }
    /// Handles a frame whose structural validation failed with `error`.
    /// Only structural density overflows (`is_density_overflow()`) may be answered as permitted
    /// oversized replies or downgraded as non-critical idless notifications; syntax, duplicate-key,
    /// root-type, batch, method, and numeric-token errors always fail closed.
    fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: crate::transport::StructuralError,
        _resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if !error.is_density_overflow() {
            return Err(AdapterRuntimeError::Frame);
        }
        self.discard_invalid_response(frame)
    }
    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError>;
    fn ingest_decoded(
        &mut self,
        frame: &Frame,
        _value: serde_json::Value,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.ingest(frame, resources)
    }
    /// Each reply of the active Turn still streaming, shown whole, once the
    /// harness's output has ended and nothing more of it can arrive.
    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError>;
    /// Output the last batch held back because it filled up, as much as fits
    /// in one batch; the pump takes it until `None` before the next frame.
    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError>;
    /// Names the Turn the last `AdapterEvent::TurnStarted` announced and
    /// returns what the harness reported for it so far.
    fn adopt_turn(
        &mut self,
        _client_message_id: RequiredText<512>,
        _resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    /// The harness session mode the Turn the last `AdapterEvent::TurnStarted`
    /// announced runs in.
    fn harness_turn_mode(&self) -> Option<&'static str> {
        None
    }
    fn harness_turn_authority(&self) -> Option<super::HarnessTurnAuthority> {
        self.harness_turn_mode()
            .map(super::HarnessTurnAuthority::SessionMode)
    }
    /// What the harness reports once the answers Sage wrote reached it: a
    /// Turn that only waited on them ends. None when nothing changed.
    fn answers_delivered(
        &mut self,
        _resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        Ok(None)
    }
    /// Refuses the Turn the last `AdapterEvent::TurnStarted` announced: what
    /// it asked is declined, and its run is stopped and read to its end
    /// without being shown. Returns the frames that do so.
    fn decline_turn(&mut self) -> Result<Vec<AdapterEgress>, AdapterRuntimeError> {
        Err(AdapterRuntimeError::UnsupportedCommand)
    }
    fn commit_mandatory_egress(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError>;
    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError>;
}

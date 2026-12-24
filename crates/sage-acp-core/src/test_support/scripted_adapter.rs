use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use sage_acp_protocol::{
    contract::{RequiredText, SageServerRequestId},
    intent::CapabilitySnapshotV1,
    session_config::ConfigIntent,
};

use crate::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterOptionalEgress,
        AdapterRuntimeError, EgressResolution, EgressToken, HarnessAdapter, RefusalDetail,
        ResourceMapper,
    },
    transport::{Frame, OutboundFrame},
};

type CapabilitiesFn = Box<dyn Fn() -> Option<CapabilitySnapshotV1> + Send>;
type RefusalDetailFn = Box<dyn Fn() -> Option<RefusalDetail> + Send>;
type BoolMutFn = Box<dyn FnMut() -> bool + Send>;
type BoolFn = Box<dyn Fn() -> bool + Send>;
type NativeRpcReplyFn = Box<dyn FnMut() -> Option<crate::goal::NativeRpcReply> + Send>;
type GoalGetFn = Box<dyn FnMut() -> AdapterOptionalEgress + Send>;
type ConfigureFn = Box<dyn FnMut(&ConfigIntent) -> AdapterOptionalEgress + Send>;
type ReadUsageFn = Box<dyn FnMut() -> Result<AdapterEgress, AdapterRuntimeError> + Send>;
type CommandFn =
    Box<dyn FnMut(&mut u64, AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> + Send>;
type CancelPermissionFn =
    Box<dyn FnMut(&SageServerRequestId) -> Result<AdapterEgress, AdapterRuntimeError> + Send>;
type IngestFn =
    Box<dyn FnMut(&Frame, &dyn ResourceMapper) -> Result<AdapterBatch, AdapterRuntimeError> + Send>;
type AdoptTurnFn = Box<
    dyn FnMut(RequiredText<512>, &dyn ResourceMapper) -> Result<AdapterBatch, AdapterRuntimeError>
        + Send,
>;
type DeclineTurnFn = Box<dyn FnMut() -> Result<Vec<AdapterEgress>, AdapterRuntimeError> + Send>;
type AnswersDeliveredFn =
    Box<dyn FnMut(&dyn ResourceMapper) -> Result<Option<AdapterBatch>, AdapterRuntimeError> + Send>;
type CommitMandatoryFn = Box<dyn FnMut(&EgressToken) -> Result<(), AdapterRuntimeError> + Send>;
type ResolveEgressFn =
    Box<dyn FnMut(EgressToken, EgressResolution) -> Result<(), AdapterRuntimeError> + Send>;

pub struct ScriptedAdapter {
    pub batches: VecDeque<AdapterBatch>,
    pub resolutions: Arc<Mutex<Vec<EgressResolution>>>,
    pub next_request: u64,
    empty_ingest_error: AdapterRuntimeError,
    capabilities: Option<CapabilitiesFn>,
    refusal_detail: Option<RefusalDetailFn>,
    defer_cancel: Option<BoolMutFn>,
    config_pending: Option<BoolFn>,
    native_rpc_pending: Option<BoolFn>,
    native_rpc_reply: Option<NativeRpcReplyFn>,
    goal_get: Option<GoalGetFn>,
    configure: Option<ConfigureFn>,
    read_usage: Option<ReadUsageFn>,
    abandon_passive_read: Option<Box<dyn FnMut() + Send>>,
    on_command: Option<CommandFn>,
    on_cancel_permission: Option<CancelPermissionFn>,
    on_ingest: Option<IngestFn>,
    on_adopt_turn: Option<AdoptTurnFn>,
    on_decline_turn: Option<DeclineTurnFn>,
    on_answers_delivered: Option<AnswersDeliveredFn>,
    on_commit_mandatory_egress: Option<CommitMandatoryFn>,
    on_resolve_egress: Option<ResolveEgressFn>,
    title: Option<String>,
    title_result: Option<Option<String>>,
    pub title_starts: Arc<Mutex<Vec<String>>>,
}

impl Default for ScriptedAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptedAdapter {
    pub fn new() -> Self {
        Self {
            batches: VecDeque::new(),
            resolutions: Arc::new(Mutex::new(Vec::new())),
            next_request: 0,
            empty_ingest_error: AdapterRuntimeError::Operation,
            capabilities: None,
            refusal_detail: None,
            defer_cancel: None,
            config_pending: None,
            native_rpc_pending: None,
            native_rpc_reply: None,
            goal_get: None,
            configure: None,
            read_usage: None,
            abandon_passive_read: None,
            on_command: None,
            on_cancel_permission: None,
            on_ingest: None,
            on_adopt_turn: None,
            on_decline_turn: None,
            on_answers_delivered: None,
            on_commit_mandatory_egress: None,
            on_resolve_egress: None,
            title: None,
            title_result: None,
            title_starts: Arc::default(),
        }
    }

    pub fn with_batches(mut self, batches: impl Into<VecDeque<AdapterBatch>>) -> Self {
        self.batches = batches.into();
        self
    }

    pub fn with_empty_ingest_error(mut self, error: AdapterRuntimeError) -> Self {
        self.empty_ingest_error = error;
        self
    }

    pub fn with_next_request(mut self, next_request: u64) -> Self {
        self.next_request = next_request;
        self
    }

    pub fn with_resolutions(mut self, resolutions: Arc<Mutex<Vec<EgressResolution>>>) -> Self {
        self.resolutions = resolutions;
        self
    }

    pub fn with_capabilities(mut self, capabilities: CapabilitySnapshotV1) -> Self {
        self.capabilities = Some(Box::new(move || Some(capabilities.clone())));
        self
    }

    pub fn with_capabilities_fn(
        mut self,
        f: impl Fn() -> Option<CapabilitySnapshotV1> + Send + 'static,
    ) -> Self {
        self.capabilities = Some(Box::new(f));
        self
    }

    pub fn with_refusal_detail(mut self, detail: Option<RefusalDetail>) -> Self {
        self.refusal_detail = Some(Box::new(move || detail.clone()));
        self
    }

    pub fn with_refusal_detail_fn(
        mut self,
        f: impl Fn() -> Option<RefusalDetail> + Send + 'static,
    ) -> Self {
        self.refusal_detail = Some(Box::new(f));
        self
    }

    pub fn with_defer_cancel(mut self, f: impl FnMut() -> bool + Send + 'static) -> Self {
        self.defer_cancel = Some(Box::new(f));
        self
    }

    pub fn with_config_pending(mut self, f: impl Fn() -> bool + Send + 'static) -> Self {
        self.config_pending = Some(Box::new(f));
        self
    }

    /// Every `start_title` records its input and immediately yields `title`.
    pub fn with_title(mut self, title: &str) -> Self {
        self.title = Some(title.to_owned());
        self
    }

    pub fn with_native_rpc_pending(mut self, f: impl Fn() -> bool + Send + 'static) -> Self {
        self.native_rpc_pending = Some(Box::new(f));
        self
    }

    pub fn on_take_native_rpc_reply(
        mut self,
        f: impl FnMut() -> Option<crate::goal::NativeRpcReply> + Send + 'static,
    ) -> Self {
        self.native_rpc_reply = Some(Box::new(f));
        self
    }

    pub fn on_goal_get(
        mut self,
        f: impl FnMut() -> AdapterOptionalEgress + Send + 'static,
    ) -> Self {
        self.goal_get = Some(Box::new(f));
        self
    }

    pub fn on_configure(
        mut self,
        f: impl FnMut(&ConfigIntent) -> AdapterOptionalEgress + Send + 'static,
    ) -> Self {
        self.configure = Some(Box::new(f));
        self
    }

    pub fn on_read_usage(
        mut self,
        f: impl FnMut() -> Result<AdapterEgress, AdapterRuntimeError> + Send + 'static,
    ) -> Self {
        self.read_usage = Some(Box::new(f));
        self
    }

    pub fn on_abandon_passive_read(mut self, f: impl FnMut() + Send + 'static) -> Self {
        self.abandon_passive_read = Some(Box::new(f));
        self
    }

    pub fn on_command(
        mut self,
        f: impl FnMut(&mut u64, AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError>
        + Send
        + 'static,
    ) -> Self {
        self.on_command = Some(Box::new(f));
        self
    }

    pub fn on_cancel_permission(
        mut self,
        f: impl FnMut(&SageServerRequestId) -> Result<AdapterEgress, AdapterRuntimeError>
        + Send
        + 'static,
    ) -> Self {
        self.on_cancel_permission = Some(Box::new(f));
        self
    }

    pub fn on_ingest(
        mut self,
        f: impl FnMut(&Frame, &dyn ResourceMapper) -> Result<AdapterBatch, AdapterRuntimeError>
        + Send
        + 'static,
    ) -> Self {
        self.on_ingest = Some(Box::new(f));
        self
    }

    pub fn on_adopt_turn(
        mut self,
        f: impl FnMut(
            RequiredText<512>,
            &dyn ResourceMapper,
        ) -> Result<AdapterBatch, AdapterRuntimeError>
        + Send
        + 'static,
    ) -> Self {
        self.on_adopt_turn = Some(Box::new(f));
        self
    }

    pub fn on_decline_turn(
        mut self,
        f: impl FnMut() -> Result<Vec<AdapterEgress>, AdapterRuntimeError> + Send + 'static,
    ) -> Self {
        self.on_decline_turn = Some(Box::new(f));
        self
    }

    pub fn on_answers_delivered(
        mut self,
        f: impl FnMut(&dyn ResourceMapper) -> Result<Option<AdapterBatch>, AdapterRuntimeError>
        + Send
        + 'static,
    ) -> Self {
        self.on_answers_delivered = Some(Box::new(f));
        self
    }

    pub fn on_commit_mandatory_egress(
        mut self,
        f: impl FnMut(&EgressToken) -> Result<(), AdapterRuntimeError> + Send + 'static,
    ) -> Self {
        self.on_commit_mandatory_egress = Some(Box::new(f));
        self
    }

    pub fn on_resolve_egress(
        mut self,
        f: impl FnMut(EgressToken, EgressResolution) -> Result<(), AdapterRuntimeError> + Send + 'static,
    ) -> Self {
        self.on_resolve_egress = Some(Box::new(f));
        self
    }
}

impl HarnessAdapter for ScriptedAdapter {
    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.capabilities.as_ref().and_then(|f| f())
    }

    fn refusal_detail(&self) -> Option<RefusalDetail> {
        self.refusal_detail.as_ref().and_then(|f| f())
    }

    fn defer_cancel(&mut self) -> bool {
        self.defer_cancel.as_mut().is_some_and(|f| f())
    }

    fn config_pending(&self) -> bool {
        self.config_pending.as_ref().is_some_and(|f| f())
    }

    fn native_rpc_pending(&self) -> bool {
        self.native_rpc_pending.as_ref().is_some_and(|f| f())
    }

    fn take_native_rpc_reply(&mut self) -> Option<crate::goal::NativeRpcReply> {
        self.native_rpc_reply.as_mut().and_then(|f| f())
    }

    fn start_title(&mut self, input: &str) -> Result<(), AdapterRuntimeError> {
        let title = self
            .title
            .clone()
            .ok_or(AdapterRuntimeError::UnsupportedCommand)?;
        self.title_starts
            .lock()
            .expect("title starts")
            .push(input.to_owned());
        self.title_result = Some(Some(title));
        Ok(())
    }

    fn take_title_result(&mut self) -> Option<Option<String>> {
        self.title_result.take()
    }

    fn goal_get(&mut self) -> AdapterOptionalEgress {
        match self.goal_get.as_mut() {
            Some(f) => f(),
            None => Ok(None),
        }
    }

    fn configure(&mut self, intent: &ConfigIntent) -> AdapterOptionalEgress {
        match self.configure.as_mut() {
            Some(f) => f(intent),
            None => Err(AdapterRuntimeError::UnsupportedCommand),
        }
    }

    fn read_usage(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        match self.read_usage.as_mut() {
            Some(f) => f(),
            None => Err(AdapterRuntimeError::UnsupportedCommand),
        }
    }

    fn abandon_passive_read(&mut self) {
        if let Some(f) = self.abandon_passive_read.as_mut() {
            f();
        }
    }

    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        if let Some(f) = self.on_command.as_mut() {
            return f(&mut self.next_request, command);
        }
        self.next_request += 1;
        let token = if matches!(command, AdapterCommand::Cancel) {
            EgressToken::cancel_request(self.next_request)
        } else {
            EgressToken::request(self.next_request)
        };
        Ok(AdapterEgress::new(
            OutboundFrame::new(format!(r#"{{"id":{}}}"#, self.next_request).into_bytes()).unwrap(),
            token,
        ))
    }

    fn cancel_permission(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        match self.on_cancel_permission.as_mut() {
            Some(f) => f(request_id).map(Some),
            None => Err(AdapterRuntimeError::UnsupportedCommand),
        }
    }

    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if let Some(f) = self.on_ingest.as_mut() {
            return f(frame, resources);
        }
        self.batches.pop_front().ok_or(self.empty_ingest_error)
    }

    fn adopt_turn(
        &mut self,
        client_message_id: RequiredText<512>,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        match self.on_adopt_turn.as_mut() {
            Some(f) => f(client_message_id, resources),
            None => Err(AdapterRuntimeError::UnsupportedCommand),
        }
    }

    fn decline_turn(&mut self) -> Result<Vec<AdapterEgress>, AdapterRuntimeError> {
        match self.on_decline_turn.as_mut() {
            Some(f) => f(),
            None => Err(AdapterRuntimeError::UnsupportedCommand),
        }
    }

    fn answers_delivered(
        &mut self,
        resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        match self.on_answers_delivered.as_mut() {
            Some(f) => f(resources),
            None => Ok(None),
        }
    }

    fn commit_mandatory_egress(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        match self.on_commit_mandatory_egress.as_mut() {
            Some(f) => f(token),
            None => Ok(()),
        }
    }

    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        match self.on_resolve_egress.as_mut() {
            Some(f) => f(token, resolution),
            None => {
                self.resolutions.lock().unwrap().push(resolution);
                Ok(())
            }
        }
    }

    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        Ok(Vec::new())
    }

    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        Ok(None)
    }
}

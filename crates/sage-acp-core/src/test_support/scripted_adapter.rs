use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use sage_acp_protocol::{intent::CapabilitySnapshotV1, session_config::ConfigIntent};

use crate::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterOptionalEgress,
        AdapterRuntimeError, EgressResolution, EgressToken, HarnessAdapter, ResourceMapper,
    },
    transport::{Frame, OutboundFrame},
};

type CapabilitiesFn = Box<dyn Fn() -> Option<CapabilitySnapshotV1> + Send>;
type BoolFn = Box<dyn Fn() -> bool + Send>;
type NativeRpcReplyFn = Box<dyn FnMut() -> Option<crate::goal::NativeRpcReply> + Send>;
type ConfigureFn = Box<dyn FnMut(&ConfigIntent) -> AdapterOptionalEgress + Send>;
type ReadUsageFn = Box<dyn FnMut() -> Result<AdapterEgress, AdapterRuntimeError> + Send>;
type CommandFn =
    Box<dyn FnMut(&mut u64, AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> + Send>;
type IngestFn =
    Box<dyn FnMut(&Frame, &dyn ResourceMapper) -> Result<AdapterBatch, AdapterRuntimeError> + Send>;
type AnswersDeliveredFn =
    Box<dyn FnMut(&dyn ResourceMapper) -> Result<Option<AdapterBatch>, AdapterRuntimeError> + Send>;

pub struct ScriptedAdapter {
    pub batches: VecDeque<AdapterBatch>,
    pub resolutions: Arc<Mutex<Vec<EgressResolution>>>,
    pub next_request: u64,
    empty_ingest_error: AdapterRuntimeError,
    capabilities: Option<CapabilitiesFn>,
    config_pending: Option<BoolFn>,
    native_rpc_pending: Option<BoolFn>,
    native_rpc_reply: Option<NativeRpcReplyFn>,
    configure: Option<ConfigureFn>,
    read_usage: Option<ReadUsageFn>,
    on_command: Option<CommandFn>,
    on_ingest: Option<IngestFn>,
    on_answers_delivered: Option<AnswersDeliveredFn>,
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
            config_pending: None,
            native_rpc_pending: None,
            native_rpc_reply: None,
            configure: None,
            read_usage: None,
            on_command: None,
            on_ingest: None,
            on_answers_delivered: None,
            title: None,
            title_result: None,
            title_starts: Arc::default(),
        }
    }

    pub fn with_capabilities_fn(
        mut self,
        f: impl Fn() -> Option<CapabilitySnapshotV1> + Send + 'static,
    ) -> Self {
        self.capabilities = Some(Box::new(f));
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

    pub fn on_command(
        mut self,
        f: impl FnMut(&mut u64, AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError>
        + Send
        + 'static,
    ) -> Self {
        self.on_command = Some(Box::new(f));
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

    pub fn on_answers_delivered(
        mut self,
        f: impl FnMut(&dyn ResourceMapper) -> Result<Option<AdapterBatch>, AdapterRuntimeError>
        + Send
        + 'static,
    ) -> Self {
        self.on_answers_delivered = Some(Box::new(f));
        self
    }
}

impl HarnessAdapter for ScriptedAdapter {
    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.capabilities.as_ref().and_then(|f| f())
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

    fn answers_delivered(
        &mut self,
        resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        match self.on_answers_delivered.as_mut() {
            Some(f) => f(resources),
            None => Ok(None),
        }
    }

    fn commit_mandatory_egress(&mut self, _token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        Ok(())
    }

    fn resolve_egress(
        &mut self,
        _token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        self.resolutions.lock().unwrap().push(resolution);
        Ok(())
    }

    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        Ok(Vec::new())
    }

    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        Ok(None)
    }
}

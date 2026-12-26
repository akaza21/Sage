use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use sage_acp_core::{Frame, FrameWriteOutcome, MessageFields, NoResources, OutboundFrame};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};
use sage_core::limits::LIMITS;

use super::{
    CodexDiscoveryContent, diagnostics,
    protocol::{ModelPages, account},
};
use crate::{
    AdmittedCodexBinding,
    admission::CodexAdmissionUnavailable,
    incoming::{IncomingEvent, IngressDisposition, validate_shape},
    state::{AdapterError, CodexAdapter},
};

const DISCOVERY_INTERLEAVED_NOTIFICATION_LIMIT: usize = 16;

#[derive(Debug, Clone, Copy)]
pub struct CodexDiscoveryDeadline {
    operation_end: Instant,
    cleanup_end: Instant,
}

impl CodexDiscoveryDeadline {
    pub fn new() -> Result<Self, CodexDiscoveryRunError> {
        let limits = LIMITS.deadlines_ms;
        let requests = 1 + LIMITS.codex.model_catalog_pages;
        let operation = limits.spawn + limits.initialize + limits.ordinary_rpc * requests;
        Self::starting_now(
            Duration::from_millis(operation),
            Duration::from_millis(limits.tree_termination + limits.explicit_close),
        )
    }

    pub(crate) fn starting_now(
        operation: Duration,
        cleanup: Duration,
    ) -> Result<Self, CodexDiscoveryRunError> {
        let end = |start: Instant, budget| {
            start
                .checked_add(budget)
                .ok_or(CodexDiscoveryRunError::Timeout)
        };
        let operation_end = end(Instant::now(), operation)?;
        Ok(Self {
            operation_end,
            cleanup_end: end(operation_end, cleanup)?,
        })
    }

    pub(crate) fn operation_remaining(
        self,
        phase_cap: Duration,
    ) -> Result<Duration, CodexDiscoveryRunError> {
        remaining(self.operation_end).map(|remaining| remaining.min(phase_cap))
    }

    pub fn ensure_operation(self) -> Result<(), CodexDiscoveryRunError> {
        remaining(self.operation_end).map(drop)
    }

    pub fn ensure_total(self) -> Result<(), CodexDiscoveryRunError> {
        remaining(self.cleanup_end).map(drop)
    }

    pub fn cleanup_end(self) -> Instant {
        self.cleanup_end
    }
}

fn remaining(end: Instant) -> Result<Duration, CodexDiscoveryRunError> {
    let remaining = end.saturating_duration_since(Instant::now());
    (!remaining.is_zero())
        .then_some(remaining)
        .ok_or(CodexDiscoveryRunError::Timeout)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodexDiscoveryRunError {
    #[error("Codex discovery protocol failed")]
    Protocol,
    #[error("Codex discovery timed out")]
    Timeout,
    #[error("Codex discovery transport ended")]
    Eof,
    #[error("Codex discovery transport failed")]
    Transport,
    #[error("Codex discovery stdout framing failed")]
    Framing,
    #[error("Codex discovery stdout reader overflowed")]
    Overflow,
    #[error("Codex discovery stdout reader disconnected")]
    ReaderDisconnected,
    #[error("Codex discovery stdin write failed")]
    Write,
    #[error("Codex discovery process launch failed")]
    Launch,
    #[error("Codex discovery launch identity verification failed")]
    LaunchIdentity,
    #[error("Codex discovery is unavailable on this platform")]
    Unavailable,
    #[error("Codex discovery binding is not admitted")]
    BindingUnavailable,
    #[error("Codex discovery authority drifted")]
    Drift,
    #[error("Codex discovery scope is invalid")]
    InvalidScope,
    #[error("Codex discovery is already running")]
    Busy,
    #[error("Codex discovery process cleanup could not prove zero processes")]
    Cleanup,
}

impl From<CodexAdmissionUnavailable> for CodexDiscoveryRunError {
    fn from(error: CodexAdmissionUnavailable) -> Self {
        match error {
            CodexAdmissionUnavailable::Drift => Self::Drift,
            CodexAdmissionUnavailable::IndependentAdmission => Self::BindingUnavailable,
        }
    }
}

impl From<AdapterError> for CodexDiscoveryRunError {
    fn from(_: AdapterError) -> Self {
        Self::Protocol
    }
}

pub(super) trait DiscoveryTransport {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome;
    fn read_frame(&mut self, timeout: Duration) -> Result<Option<Frame>, CodexDiscoveryRunError>;
    fn revalidate(&self) -> Result<(), CodexDiscoveryRunError>;
    fn close_stdin(&mut self);
    fn terminate_zero(
        &mut self,
        failed: bool,
        cleanup_end: Instant,
    ) -> Result<(), CodexDiscoveryRunError>;
}

pub(super) struct DiscoverySession<'a, T> {
    pub(super) adapter: CodexAdapter,
    pub(super) transport: &'a mut T,
    pub(super) deadline: CodexDiscoveryDeadline,
    pub(super) last_id: u64,
}

impl<'a, T: DiscoveryTransport> DiscoverySession<'a, T> {
    pub(super) fn new(
        binding: &AdmittedCodexBinding,
        runtime_epoch: RuntimeEpoch,
        transport: &'a mut T,
        deadline: CodexDiscoveryDeadline,
    ) -> Self {
        let session = format!("session-codex-discovery-{}", runtime_epoch.get());
        let session = SageAgentSessionId::parse(session).expect("bounded discovery identity");
        Self {
            adapter: CodexAdapter::from_admitted_binding(binding, runtime_epoch, session),
            transport,
            deadline,
            last_id: 0,
        }
    }

    pub(super) fn finish<R>(
        self,
        result: Result<R, CodexDiscoveryRunError>,
    ) -> Result<R, CodexDiscoveryRunError> {
        self.transport.close_stdin();
        let ended = (self.transport).terminate_zero(result.is_err(), self.deadline.cleanup_end);
        match ended {
            Ok(()) => result,
            Err(CodexDiscoveryRunError::Cleanup) => Err(CodexDiscoveryRunError::Cleanup),
            Err(error) => Err(result.err().unwrap_or(error)),
        }
    }

    pub(super) fn initialize(&mut self) -> Result<(), CodexDiscoveryRunError> {
        let id = self.next_id();
        let request = self.adapter.initialize(id)?;
        self.write(request.bytes)?;
        let frame = self.read(LIMITS.deadlines_ms.initialize)?;
        diagnostics::log_initialize_response(&frame);
        response_result(&frame, id)?;
        match self.adapter.ingest(frame.as_bytes(), &NoResources)? {
            IngressDisposition::Events(events)
                if matches!(events.as_slice(), [IncomingEvent::Initialized { .. }]) => {}
            _ => return Err(CodexDiscoveryRunError::Protocol),
        }
        let initialized = self.adapter.initialized()?;
        self.write(initialized)
    }

    pub(super) fn discover(&mut self) -> Result<CodexDiscoveryContent, CodexDiscoveryRunError> {
        const PROTOCOL: CodexDiscoveryRunError = CodexDiscoveryRunError::Protocol;
        self.initialize()?;
        self.revalidate()?;
        let account_id = self.send("account/read", json!({}))?;
        self.revalidate()?;
        let mut pages = ModelPages::default();
        let mut models_id = Some(self.send("model/list", pages.request())?);
        let mut signed_in = None;
        while signed_in.is_none() || models_id.is_some() {
            let frame = self.read(LIMITS.deadlines_ms.ordinary_rpc)?;
            let id = response_id(&frame)?;
            if id == account_id && signed_in.is_none() {
                signed_in = Some(account(&response_result(&frame, id)?).ok_or(PROTOCOL)?);
            } else if Some(id) == models_id {
                (pages.accept(&response_result(&frame, id)?)).ok_or(PROTOCOL)?;
                models_id = None;
            } else {
                return Err(PROTOCOL);
            }
            if signed_in.is_some() && models_id.is_none() && !pages.complete {
                self.revalidate()?;
                models_id = Some(self.send("model/list", pages.request())?);
            }
        }
        self.revalidate()?;
        Ok(pages.into_content(signed_in.ok_or(PROTOCOL)?))
    }

    fn revalidate(&self) -> Result<(), CodexDiscoveryRunError> {
        self.deadline.ensure_operation()?;
        self.transport.revalidate()
    }

    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    pub(super) fn ask(
        &mut self,
        method: &str,
        timeout_ms: u64,
    ) -> Result<(u64, Frame), CodexDiscoveryRunError> {
        let id = self.send(method, json!({}))?;
        Ok((id, self.read(timeout_ms)?))
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64, CodexDiscoveryRunError> {
        let id = self.next_id();
        let request = json!({"id": id, "method": method, "params": params});
        self.write(request.to_string().into_bytes())?;
        Ok(id)
    }

    fn write(&mut self, bytes: Vec<u8>) -> Result<(), CodexDiscoveryRunError> {
        self.deadline.ensure_operation()?;
        let frame = OutboundFrame::new(bytes).map_err(|_| CodexDiscoveryRunError::Protocol)?;
        log_request(&frame);
        match self.transport.write(&frame) {
            FrameWriteOutcome::Complete => Ok(()),
            FrameWriteOutcome::ZeroByteFailure | FrameWriteOutcome::DeliveryUnknown { .. } => {
                Err(CodexDiscoveryRunError::Write)
            }
        }
    }

    fn read(&mut self, timeout_ms: u64) -> Result<Frame, CodexDiscoveryRunError> {
        for _ in 0..DISCOVERY_INTERLEAVED_NOTIFICATION_LIMIT {
            let timeout = Duration::from_millis(timeout_ms);
            let timeout = self.deadline.operation_remaining(timeout)?;
            let frame = self.transport.read_frame(timeout)?;
            let frame = frame.ok_or(CodexDiscoveryRunError::Eof)?;
            if !is_interleaved_notification(&frame) {
                return Ok(frame);
            }
        }
        Err(CodexDiscoveryRunError::Protocol)
    }
}

pub(super) fn response_result(
    frame: &Frame,
    expected: u64,
) -> Result<Map<String, Value>, CodexDiscoveryRunError> {
    let answer = serde_json::from_slice(frame.as_bytes()).ok();
    let answer = answer.filter(|answer| validate_shape(answer).is_ok());
    let Some(Value::Object(mut answer)) = answer else {
        return Err(CodexDiscoveryRunError::Protocol);
    };
    if answer.number("id") != Some(expected)
        || answer.contains_key("error")
        || answer.contains_key("method")
    {
        tracing::warn!(
            expected_response_id = expected,
            response_id = ?answer.get("id"),
            json_rpc_error_code = ?answer.get("error").and_then(|error| error.get("code")),
            json_rpc_error_message = ?answer.get("error").and_then(|error| error.get("message")),
            response_fields = ?answer.keys().collect::<Vec<_>>(),
            json_rpc_method = ?answer.get("method"),
            json_rpc_params = ?answer.get("params"),
            "Codex discovery response failed JSON-RPC correlation"
        );
        return Err(CodexDiscoveryRunError::Protocol);
    }
    match answer.remove("result") {
        Some(Value::Object(result)) => Ok(result),
        _ => Err(CodexDiscoveryRunError::Protocol),
    }
}

fn response_id(frame: &Frame) -> Result<u64, CodexDiscoveryRunError> {
    let response_id = serde_json::from_slice::<Value>(frame.as_bytes())
        .ok()
        .and_then(|value| value.number("id"))
        .ok_or(CodexDiscoveryRunError::Protocol)?;
    tracing::info!(
        json_rpc_response_id = response_id,
        response_bytes = frame.as_bytes().len(),
        "Codex discovery response frame received"
    );
    Ok(response_id)
}

fn is_interleaved_notification(frame: &Frame) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(frame.as_bytes()) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    let Some(method) = object.text("method") else {
        return false;
    };
    let notification = object.keys().all(|key| {
        matches!(
            key.as_str(),
            "method" | "params" | "emittedAtMs" | "jsonrpc"
        )
    }) && object
        .get("params")
        .is_none_or(|params| params.is_object() || params.is_array())
        && object
            .get("emittedAtMs")
            .is_none_or(|emitted_at| emitted_at.as_u64().is_some());
    if !notification {
        return false;
    }
    if matches!(method, "account/updated" | "remoteControl/status/changed") {
        tracing::info!(
            json_rpc_method = method,
            json_rpc_params = ?object.get("params"),
            "Codex discovery ignored an interleaved Codex notification"
        );
    } else {
        tracing::info!(
            json_rpc_method = method,
            notification_bytes = frame.as_bytes().len(),
            "Codex discovery ignored an interleaved Codex notification"
        );
    }
    true
}

fn log_request(frame: &OutboundFrame) {
    let Ok(value) = serde_json::from_slice::<Value>(frame.payload()) else {
        tracing::warn!("Codex discovery refused to log a non-JSON outbound frame");
        return;
    };
    let Some(object) = value.as_object() else {
        tracing::warn!("Codex discovery refused to log a non-object outbound frame");
        return;
    };
    tracing::info!(
        json_rpc_id = ?object.get("id"),
        json_rpc_method = ?object.get("method"),
        json_rpc_params = ?object.get("params"),
        "Codex discovery request sent"
    );
}

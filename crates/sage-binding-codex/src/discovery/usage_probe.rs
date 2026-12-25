use sage_acp_core::MessageFields;
use std::time::Duration;

use serde_json::json;

use crate::incoming::{INVALID_REQUEST, rate_limits::RateLimits};
use crate::turn_policy::modes_forbidden_by;
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    usage::{UsageProbeOutcome, UsageSnapshot},
};

use super::{
    CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryDeadline, CodexDiscoveryProtocol,
    CodexDiscoveryRunError,
    runner::{DiscoveryTransport, execute, is_interleaved_notification, write_frame},
    schema::{json_request, response_result},
};

const READ_TIMEOUT_MS: u64 = 3_000;
const MAX_SKIPPED_FRAMES: usize = 16;

pub(super) struct ProbedAccount {
    pub content: CodexDiscoveryContent,
    pub forbidden_modes: Vec<SessionAccessMode>,
    pub usage: Option<UsageSnapshot>,
}

pub(super) fn run_discovery_protocol_with_usage(
    protocol: &mut CodexDiscoveryProtocol,
    transport: &mut dyn DiscoveryTransport,
    runtime_epoch: u64,
    deadline: CodexDiscoveryDeadline,
) -> Result<ProbedAccount, CodexDiscoveryRunError> {
    let result = execute(protocol, transport, deadline);
    let forbidden_modes = match (&result, protocol.next_probe_id()) {
        (Ok(_), Ok(id)) => read_forbidden_modes(transport, id, deadline),
        _ => Vec::new(),
    };
    let usage = match &result {
        Ok(content) if content.account != CodexAccountSnapshot::SignedOut => {
            protocol.next_probe_id().ok().and_then(|id| {
                match read_rate_limits_on_transport(transport, id, deadline) {
                    UsageProbeOutcome::Limits(snap) => Some(snap),
                    _ => None,
                }
            })
        }
        _ => None,
    };
    transport.close_stdin();
    let zero = transport.terminate_zero(result.is_err(), deadline);
    match (result, zero) {
        (Ok(content), Ok(zero)) if zero.runtime_epoch() == runtime_epoch => Ok(ProbedAccount {
            content,
            forbidden_modes,
            usage,
        }),
        (Err(error), Ok(zero)) if zero.runtime_epoch() == runtime_epoch => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(_), Err(CodexDiscoveryRunError::Cleanup)) => Err(CodexDiscoveryRunError::Cleanup),
        (Err(error), Err(_)) => Err(error),
        _ => Err(CodexDiscoveryRunError::Cleanup),
    }
}

fn read_forbidden_modes(
    transport: &mut dyn DiscoveryTransport,
    request_id: u64,
    deadline: CodexDiscoveryDeadline,
) -> Vec<SessionAccessMode> {
    ask(transport, request_id, "configRequirements/read", deadline)
        .and_then(|reply| response_result(&reply, request_id).ok())
        .and_then(|result| Some(modes_forbidden_by(result.get("requirements")?.as_object()?)))
        .unwrap_or_default()
}

pub(super) fn read_rate_limits_on_transport(
    transport: &mut dyn DiscoveryTransport,
    request_id: u64,
    deadline: CodexDiscoveryDeadline,
) -> UsageProbeOutcome {
    let Some(frame) = ask(transport, request_id, "account/rateLimits/read", deadline) else {
        return UsageProbeOutcome::TransientFailure;
    };
    if let Ok(result) = response_result(&frame, request_id) {
        return match RateLimits::read(&result) {
            Some(limits) => UsageProbeOutcome::Limits(limits.snapshot()),
            None => UsageProbeOutcome::Unavailable,
        };
    }
    if is_invalid_request_error_for(&frame, request_id) {
        return UsageProbeOutcome::Unavailable;
    }
    UsageProbeOutcome::TransientFailure
}

fn ask(
    transport: &mut dyn DiscoveryTransport,
    request_id: u64,
    method: &str,
    deadline: CodexDiscoveryDeadline,
) -> Option<sage_acp_core::Frame> {
    let request = json_request(request_id, method, json!({})).ok()?;
    write_frame(transport, request.into_frame(), deadline).ok()?;
    read_non_notification(transport, deadline, Duration::from_millis(READ_TIMEOUT_MS))
}

fn is_invalid_request_error_for(frame: &sage_acp_core::Frame, request_id: u64) -> bool {
    serde_json::from_slice::<serde_json::Value>(frame.as_bytes())
        .ok()
        .is_some_and(|v| {
            v.number("id") == Some(request_id)
                && v.pointer("/error/code").and_then(serde_json::Value::as_i64)
                    == Some(INVALID_REQUEST)
        })
}

pub(super) fn run_usage_only(
    protocol: &mut CodexDiscoveryProtocol,
    transport: &mut dyn DiscoveryTransport,
    runtime_epoch: u64,
    deadline: CodexDiscoveryDeadline,
) -> UsageProbeOutcome {
    let outcome = execute_usage_only(protocol, transport, deadline);
    transport.close_stdin();
    let failed = matches!(outcome, UsageProbeOutcome::TransientFailure);
    let zero = transport.terminate_zero(failed, deadline);
    match zero {
        Ok(zero) if zero.runtime_epoch() == runtime_epoch => outcome,
        _ => UsageProbeOutcome::TransientFailure,
    }
}

fn execute_usage_only(
    protocol: &mut CodexDiscoveryProtocol,
    transport: &mut dyn DiscoveryTransport,
    deadline: CodexDiscoveryDeadline,
) -> UsageProbeOutcome {
    if deadline.ensure_operation().is_err() {
        return UsageProbeOutcome::TransientFailure;
    }
    let Ok(request) = protocol.initialize_request() else {
        return UsageProbeOutcome::TransientFailure;
    };
    if write_frame(transport, request.into_frame(), deadline).is_err() {
        return UsageProbeOutcome::TransientFailure;
    }
    let init_timeout = Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.initialize);
    let Some(init_frame) = read_non_notification(transport, deadline, init_timeout) else {
        return UsageProbeOutcome::TransientFailure;
    };
    let Ok(initialized) = protocol.accept_initialize(&init_frame) else {
        return UsageProbeOutcome::TransientFailure;
    };
    if write_frame(transport, initialized, deadline).is_err() {
        return UsageProbeOutcome::TransientFailure;
    }
    let Ok(id) = protocol.next_probe_id() else {
        return UsageProbeOutcome::TransientFailure;
    };
    read_rate_limits_on_transport(transport, id, deadline)
}

fn read_non_notification(
    transport: &mut dyn DiscoveryTransport,
    deadline: CodexDiscoveryDeadline,
    phase_cap: Duration,
) -> Option<sage_acp_core::Frame> {
    for _ in 0..MAX_SKIPPED_FRAMES {
        let timeout = deadline.operation_remaining(phase_cap).ok()?;
        let frame = transport.read_frame(timeout).ok()??;
        if is_interleaved_notification(&frame) {
            continue;
        }
        return Some(frame);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::runner::{DiscoveryZeroProcess, RevalidationCheckpoint};
    use sage_acp_core::{Frame, FrameWriteOutcome, IncrementalFrameDecoder, OutboundFrame};

    struct StubTransport(Option<Result<Option<Frame>, CodexDiscoveryRunError>>);

    impl DiscoveryTransport for StubTransport {
        fn write(&mut self, _: &OutboundFrame) -> FrameWriteOutcome {
            FrameWriteOutcome::Complete
        }
        fn read_frame(&mut self, _: Duration) -> Result<Option<Frame>, CodexDiscoveryRunError> {
            self.0.take().unwrap_or(Ok(None))
        }
        fn revalidate(&self, _: RevalidationCheckpoint) -> Result<(), CodexDiscoveryRunError> {
            Ok(())
        }
        fn close_stdin(&mut self) {}
        fn terminate_zero(
            &mut self,
            _: bool,
            _: CodexDiscoveryDeadline,
        ) -> Result<DiscoveryZeroProcess, CodexDiscoveryRunError> {
            Ok(DiscoveryZeroProcess::fixture(1))
        }
    }

    fn make_frame(v: serde_json::Value) -> Frame {
        let mut bytes = serde_json::to_vec(&v).unwrap();
        bytes.push(b'\n');
        IncrementalFrameDecoder::new()
            .push_chunk(&bytes)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn usage_probe_classifies_only_invalid_request_as_unavailable() {
        let cases = [
            (
                "signed-out -32600",
                Ok(Some(make_frame(json!({
                    "id": 7,
                    "error": { "code": -32600, "message": "chatgpt authentication required" }
                })))),
                UsageProbeOutcome::Unavailable,
            ),
            (
                "transient backend -32603",
                Ok(Some(make_frame(json!({
                    "id": 7,
                    "error": { "code": -32603, "message": "failed to fetch codex rate limits" }
                })))),
                UsageProbeOutcome::TransientFailure,
            ),
            (
                "timeout",
                Err(CodexDiscoveryRunError::Timeout),
                UsageProbeOutcome::TransientFailure,
            ),
        ];
        for (label, reply, expected) in cases {
            let mut transport = StubTransport(Some(reply));
            let deadline =
                CodexDiscoveryDeadline::for_test(Duration::from_secs(5), Duration::from_secs(1));
            assert_eq!(
                read_rate_limits_on_transport(&mut transport, 7, deadline),
                expected,
                "case {label}"
            );
        }
    }
}

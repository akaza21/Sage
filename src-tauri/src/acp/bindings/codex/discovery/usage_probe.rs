use std::time::Duration;

use serde_json::json;

use crate::acp::bindings::codex::incoming::rate_limits::RateLimits;
use sage_acp_protocol::usage::UsageSnapshot;

use super::{
    CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryDeadline, CodexDiscoveryProtocol,
    CodexDiscoveryRunError,
    runner::{DiscoveryTransport, execute, is_interleaved_notification, write_frame},
    schema::{json_request, response_result},
};

const RATE_LIMITS_READ_TIMEOUT_MS: u64 = 3_000;
const MAX_SKIPPED_FRAMES: usize = 16;

/// Runs discovery and piggybacks a best-effort `account/rateLimits/read` on
/// the same connection before shutdown so Codex quota windows populate with
/// zero extra child processes and zero prompts.
pub(super) fn run_discovery_protocol_with_usage(
    protocol: &mut CodexDiscoveryProtocol,
    transport: &mut dyn DiscoveryTransport,
    runtime_epoch: u64,
    deadline: CodexDiscoveryDeadline,
) -> Result<(CodexDiscoveryContent, Option<UsageSnapshot>), CodexDiscoveryRunError> {
    let result = execute(protocol, transport, deadline);
    let usage = match &result {
        Ok(content) if content.account != CodexAccountSnapshot::SignedOut => protocol
            .next_probe_id()
            .ok()
            .and_then(|id| read_rate_limits_on_transport(transport, id, deadline)),
        _ => None,
    };
    transport.close_stdin();
    let zero = transport.terminate_zero(result.is_err(), deadline);
    match (result, zero) {
        (Ok(content), Ok(zero)) if zero.runtime_epoch() == runtime_epoch => Ok((content, usage)),
        (Err(error), Ok(zero)) if zero.runtime_epoch() == runtime_epoch => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(_), Err(CodexDiscoveryRunError::Cleanup)) => Err(CodexDiscoveryRunError::Cleanup),
        (Err(error), Err(_)) => Err(error),
        _ => Err(CodexDiscoveryRunError::Cleanup),
    }
}

/// Reads Codex's account rate limits on an already-initialized discovery
/// transport without starting a thread or sending a prompt. Best-effort:
/// any timeout, EOF, or protocol refusal returns `None` so model discovery
/// is never blocked by a CLI build or fixture that omits rate limits.
pub(super) fn read_rate_limits_on_transport(
    transport: &mut dyn DiscoveryTransport,
    request_id: u64,
    deadline: CodexDiscoveryDeadline,
) -> Option<UsageSnapshot> {
    let request = json_request(request_id, "account/rateLimits/read", json!({})).ok()?;
    write_frame(transport, request.into_frame(), deadline).ok()?;
    for _ in 0..MAX_SKIPPED_FRAMES {
        let timeout = deadline
            .operation_remaining(Duration::from_millis(RATE_LIMITS_READ_TIMEOUT_MS))
            .ok()?;
        let frame = transport.read_frame(timeout).ok()??;
        if is_interleaved_notification(&frame) {
            continue;
        }
        let result = response_result(&frame, request_id).ok()?;
        return RateLimits::read(&result).map(|limits| limits.snapshot());
    }
    None
}

/// Runs a lightweight `initialize` + `account/rateLimits/read` exchange and
/// tears down the process cleanly without starting a thread or prompt.
pub(super) fn run_usage_only(
    protocol: &mut CodexDiscoveryProtocol,
    transport: &mut dyn DiscoveryTransport,
    runtime_epoch: u64,
    deadline: CodexDiscoveryDeadline,
) -> Option<UsageSnapshot> {
    let snapshot = execute_usage_only(protocol, transport, deadline);
    transport.close_stdin();
    let zero = transport.terminate_zero(snapshot.is_none(), deadline);
    match zero {
        Ok(zero) if zero.runtime_epoch() == runtime_epoch => snapshot,
        _ => None,
    }
}

fn execute_usage_only(
    protocol: &mut CodexDiscoveryProtocol,
    transport: &mut dyn DiscoveryTransport,
    deadline: CodexDiscoveryDeadline,
) -> Option<UsageSnapshot> {
    deadline.ensure_operation().ok()?;
    let request = protocol.initialize_request().ok()?;
    write_frame(transport, request.into_frame(), deadline).ok()?;
    let init_timeout = Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.initialize);
    let init_frame = read_non_notification(transport, deadline, init_timeout)?;
    let initialized = protocol.accept_initialize(&init_frame).ok()?;
    write_frame(transport, initialized, deadline).ok()?;
    let id = protocol.next_probe_id().ok()?;
    read_rate_limits_on_transport(transport, id, deadline)
}

fn read_non_notification(
    transport: &mut dyn DiscoveryTransport,
    deadline: CodexDiscoveryDeadline,
    phase_cap: Duration,
) -> Option<crate::acp::transport::Frame> {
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
    use crate::acp::{
        bindings::codex::discovery::{
            CodexDiscoveryRunError, DiscoveryZeroProcess, RevalidationCheckpoint,
        },
        transport::{Frame, FrameWriteOutcome, IncrementalFrameDecoder, OutboundFrame},
    };
    use sage_acp_protocol::contract::RuntimeEpoch;
    use std::collections::VecDeque;

    struct ScriptedTransport {
        inbound: VecDeque<Frame>,
        outbound: Vec<serde_json::Value>,
    }

    impl DiscoveryTransport for ScriptedTransport {
        fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
            let value = serde_json::from_slice(frame.payload()).expect("json");
            self.outbound.push(value);
            FrameWriteOutcome::Complete
        }

        fn read_frame(
            &mut self,
            _timeout: Duration,
        ) -> Result<Option<Frame>, CodexDiscoveryRunError> {
            Ok(self.inbound.pop_front())
        }

        fn revalidate(
            &self,
            _checkpoint: RevalidationCheckpoint,
        ) -> Result<(), CodexDiscoveryRunError> {
            Ok(())
        }

        fn close_stdin(&mut self) {}

        fn terminate_zero(
            &mut self,
            _protocol_failure: bool,
            _deadline: CodexDiscoveryDeadline,
        ) -> Result<DiscoveryZeroProcess, CodexDiscoveryRunError> {
            Ok(DiscoveryZeroProcess::reaped(1))
        }
    }

    fn frame(value: serde_json::Value) -> Frame {
        let mut bytes = serde_json::to_vec(&value).unwrap();
        bytes.push(b'\n');
        let mut decoder = IncrementalFrameDecoder::new();
        decoder.push_chunk(&bytes).unwrap().expect("decoded frame")
    }

    #[test]
    fn reads_rate_limits_promptlessly_and_skips_startup_notifications() {
        let mut transport = ScriptedTransport {
            inbound: VecDeque::from([
                frame(json!({"method": "account/updated", "params": {"planType": "plus"}})),
                frame(json!({
                    "id": 4,
                    "result": {
                        "rateLimits": {
                            "limitId": "codex",
                            "planType": "plus",
                            "primary": {"usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1_800_000_000},
                            "secondary": {"usedPercent": 34, "windowDurationMins": 10_080, "resetsAt": 1_800_500_000}
                        },
                        "rateLimitsByLimitId": {
                            "spark": {
                                "limitId": "spark",
                                "limitName": "Spark",
                                "primary": {"usedPercent": 7, "windowDurationMins": 10_080, "resetsAt": 1_800_500_000}
                            }
                        }
                    }
                })),
            ]),
            outbound: Vec::new(),
        };
        let deadline =
            CodexDiscoveryDeadline::for_test(Duration::from_secs(5), Duration::from_secs(2));
        let snapshot = read_rate_limits_on_transport(&mut transport, 4, deadline)
            .expect("rate limits snapshot");
        assert_eq!(transport.outbound.len(), 1);
        assert_eq!(transport.outbound[0]["method"], "account/rateLimits/read");
        assert_eq!(snapshot.plan.as_deref(), Some("Plus"));
        assert_eq!(snapshot.windows.len(), 3);
        assert_eq!(snapshot.windows[0].used_percent, 12);
        assert_eq!(snapshot.windows[0].window_minutes, Some(300));
        assert_eq!(snapshot.windows[1].used_percent, 34);
        assert_eq!(snapshot.windows[1].window_minutes, Some(10_080));
        assert_eq!(snapshot.windows[2].label.as_deref(), Some("Spark"));
        assert_eq!(snapshot.windows[2].used_percent, 7);
    }

    #[test]
    fn usage_only_returns_none_gracefully_when_server_closes_without_rate_limits() {
        let mut protocol = CodexDiscoveryProtocol::for_test([7; 32], RuntimeEpoch::new(1).unwrap());
        let mut transport = ScriptedTransport {
            inbound: VecDeque::from([frame(json!({
                "id": 1,
                "result": {"userAgent": "codex/0.167.1"}
            }))]),
            outbound: Vec::new(),
        };
        let deadline =
            CodexDiscoveryDeadline::for_test(Duration::from_secs(5), Duration::from_secs(2));
        assert!(run_usage_only(&mut protocol, &mut transport, 1, deadline).is_none());
    }
}

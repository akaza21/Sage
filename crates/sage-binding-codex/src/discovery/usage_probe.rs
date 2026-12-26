use sage_acp_core::MessageFields;
use sage_acp_protocol::{access_mode::SessionAccessMode, usage::UsageSnapshot};

use super::{
    CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryRunError,
    runner::{DiscoverySession, DiscoveryTransport, response_result},
};
use crate::{
    incoming::{INVALID_REQUEST, rate_limits::RateLimits},
    turn_policy::modes_forbidden_by,
};

const READ_TIMEOUT_MS: u64 = 3_000;

pub(super) struct ProbedAccount {
    pub content: CodexDiscoveryContent,
    pub forbidden_modes: Vec<SessionAccessMode>,
    pub usage: Option<UsageSnapshot>,
}

impl<T: DiscoveryTransport> DiscoverySession<'_, T> {
    pub(super) fn probe(mut self) -> Result<ProbedAccount, CodexDiscoveryRunError> {
        let probed = self.discover().map(|content| {
            let forbidden_modes = self.forbidden_modes().unwrap_or_default();
            let signed_in = content.account != CodexAccountSnapshot::SignedOut;
            ProbedAccount {
                usage: (signed_in.then(|| self.rate_limits())).and_then(|usage| usage.ok()?),
                content,
                forbidden_modes,
            }
        });
        self.finish(probed)
    }

    pub(super) fn probe_usage(mut self) -> Result<Option<UsageSnapshot>, CodexDiscoveryRunError> {
        let usage = self.initialize().and_then(|()| self.rate_limits());
        self.finish(usage)
    }

    fn forbidden_modes(&mut self) -> Option<Vec<SessionAccessMode>> {
        let (id, frame) = self.ask("configRequirements/read", READ_TIMEOUT_MS).ok()?;
        let result = response_result(&frame, id).ok()?;
        Some(modes_forbidden_by(result.object("requirements")?))
    }

    fn rate_limits(&mut self) -> Result<Option<UsageSnapshot>, CodexDiscoveryRunError> {
        let (id, frame) = self.ask("account/rateLimits/read", READ_TIMEOUT_MS)?;
        match response_result(&frame, id) {
            Ok(result) => Ok(RateLimits::read(&result).map(|limits| limits.snapshot())),
            Err(_) if refused_as_invalid(frame.as_bytes(), id) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn refused_as_invalid(answer: &[u8], id: u64) -> bool {
    serde_json::from_slice::<serde_json::Value>(answer).is_ok_and(|answer| {
        answer.number("id") == Some(id)
            && answer.pointer("/error/code").and_then(|code| code.as_i64()) == Some(INVALID_REQUEST)
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::*;
    use crate::{CodexAdapter, discovery::runner::CodexDiscoveryDeadline};
    use sage_acp_core::{Frame, FrameWriteOutcome, IncrementalFrameDecoder, OutboundFrame};
    use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

    struct StubTransport(Option<Result<Option<Frame>, CodexDiscoveryRunError>>);

    impl DiscoveryTransport for StubTransport {
        fn write(&mut self, _: &OutboundFrame) -> FrameWriteOutcome {
            FrameWriteOutcome::Complete
        }
        fn read_frame(&mut self, _: Duration) -> Result<Option<Frame>, CodexDiscoveryRunError> {
            self.0.take().unwrap_or(Ok(None))
        }
        fn revalidate(&self) -> Result<(), CodexDiscoveryRunError> {
            Ok(())
        }
        fn close_stdin(&mut self) {}
        fn terminate_zero(&mut self, _: bool, _: Instant) -> Result<(), CodexDiscoveryRunError> {
            Ok(())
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
                Ok(None),
            ),
            (
                "transient backend -32603",
                Ok(Some(make_frame(json!({
                    "id": 7,
                    "error": { "code": -32603, "message": "failed to fetch codex rate limits" }
                })))),
                Err(CodexDiscoveryRunError::Protocol),
            ),
            (
                "timeout",
                Err(CodexDiscoveryRunError::Timeout),
                Err(CodexDiscoveryRunError::Timeout),
            ),
        ];
        for (label, reply, expected) in cases {
            let mut transport = StubTransport(Some(reply));
            let mut session = DiscoverySession {
                adapter: CodexAdapter::for_test(
                    [1; 32],
                    RuntimeEpoch::new(1).unwrap(),
                    SageAgentSessionId::parse("session-probe").unwrap(),
                ),
                transport: &mut transport,
                deadline: CodexDiscoveryDeadline::starting_now(
                    Duration::from_secs(5),
                    Duration::from_secs(1),
                )
                .unwrap(),
                last_id: 6,
            };
            assert_eq!(session.rate_limits(), expected, "case {label}");
        }
    }
}

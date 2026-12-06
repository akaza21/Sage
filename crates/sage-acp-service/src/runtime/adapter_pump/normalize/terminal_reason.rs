use sage_acp_protocol::{contract::SafeText, lifecycle::TurnTerminalReason};

use super::super::{
    coalescer::NormalizedFact,
    events::{DurableAdapterEvent, TurnScope},
};

pub(super) fn normalize(
    scope: TurnScope,
    reason: TurnTerminalReason,
    message: Option<SafeText<8192>>,
    remediation: Option<&'static str>,
    resets_at_ms: Option<i64>,
    now_millis: i64,
) -> NormalizedFact {
    let message = message.map(|message| message.as_str().to_owned());
    let remediation = crate::runtime::terminal_detail::remediation(remediation);
    let bytes =
        message.as_ref().map_or(0, String::len) + remediation.as_ref().map_or(0, String::len);
    NormalizedFact::new(
        DurableAdapterEvent::TerminalReason {
            scope,
            reason,
            message,
            remediation,
            resets_at_ms: resets_at_ms.filter(|ts| *ts > 0),
            now_millis,
        },
        bytes,
    )
}

use sage_acp_protocol::intent::NormalizedPayload;

use super::super::{coalescer::NormalizedFact, events::DurableAdapterEvent};

pub(crate) fn control_critical(fact: &NormalizedFact) -> bool {
    match &fact.event {
        DurableAdapterEvent::PermissionRequest { .. } => true,
        DurableAdapterEvent::PermissionResolved { .. } => true,
        DurableAdapterEvent::Turn { state, .. } => state.is_terminal(),
        DurableAdapterEvent::RuntimePayload { payload, .. } => matches!(
            payload,
            NormalizedPayload::Error { .. } | NormalizedPayload::Unsupported { .. }
        ),
        DurableAdapterEvent::UsageSnapshot { .. } => false,
        DurableAdapterEvent::TurnSpend { .. } => false,
        DurableAdapterEvent::TerminalReason { .. } => true,
        DurableAdapterEvent::Item { payload, .. } => {
            matches!(payload, NormalizedPayload::UserPrompt { .. })
        }
        DurableAdapterEvent::ChildThreadItem { .. } => false,
        DurableAdapterEvent::ChildLiveItem { .. } => false,
        DurableAdapterEvent::ChildTurnStatus { .. } => false,
        DurableAdapterEvent::FilePair { .. } => false,
        DurableAdapterEvent::AgentWrite { .. } => false,
        DurableAdapterEvent::ActivityItem(_) => false,
        DurableAdapterEvent::Session { .. } => false,
    }
}

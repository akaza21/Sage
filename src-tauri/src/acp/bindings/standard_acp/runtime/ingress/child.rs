use crate::acp::bindings::adapter::{
    AdapterBatchBuilder, AdapterEvent as SharedEvent, AdapterRuntimeError,
};

use super::super::super::translator::AdapterEvent as StandardEvent;
use super::StandardAcpRuntime;

impl StandardAcpRuntime {
    pub(super) fn push_child_event(
        &self,
        batch: &mut AdapterBatchBuilder,
        event: StandardEvent,
    ) -> Result<Option<StandardEvent>, AdapterRuntimeError> {
        match event {
            StandardEvent::ChildThreadItem {
                external_key,
                lifecycle,
                payload,
                child_thread_id,
            } => {
                batch.push_event(SharedEvent::ChildThreadItem {
                    id: self.item_identity(external_key)?,
                    lifecycle,
                    payload,
                    child_thread_id,
                })?;
                Ok(None)
            }
            StandardEvent::ChildLiveItem {
                child_thread_id,
                child_turn_id,
                item_id,
                role,
                lifecycle,
                tool_state,
                payload,
            } => {
                batch.push_event(SharedEvent::ChildLiveItem {
                    child_thread_id,
                    child_turn_id,
                    item_id,
                    role,
                    lifecycle,
                    tool_state,
                    payload,
                })?;
                Ok(None)
            }
            StandardEvent::ChildTurnStatus {
                child_thread_id,
                child_turn_id,
                status,
            } => {
                batch.push_event(SharedEvent::ChildTurnStatus {
                    child_thread_id,
                    child_turn_id,
                    status,
                })?;
                Ok(None)
            }
            StandardEvent::UsageLimit(limit) => {
                if let Some(active) = self.active.as_ref()
                    && let Some(notice) =
                        super::super::super::translator::usage::build_usage_limit_notice(
                            self.profile.agent_label,
                            &limit,
                        )
                {
                    batch.push_event(SharedEvent::Session {
                        id: self.session_identity(active.external_id.clone()),
                        event: sage_acp_protocol::intent::session_event::SessionScopedEvent::Notice(
                            notice,
                        ),
                    })?;
                }
                batch.push_event(SharedEvent::TerminalReason {
                    id: self.turn_identity()?,
                    reason: sage_acp_protocol::lifecycle::TurnTerminalReason::UsageLimit,
                    message: sage_acp_protocol::contract::SafeText::new(
                        "turnTerminalReasonMessage",
                        limit.message.as_str(),
                    )
                    .ok(),
                    remediation: Some(
                        "Wait until your usage limit resets, or switch to another model or harness.",
                    ),
                    resets_at_ms: limit.resets_at_ms,
                })?;
                Ok(None)
            }
            other => Ok(Some(other)),
        }
    }
}

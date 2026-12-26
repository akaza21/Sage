use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::lifecycle::{ItemLifecycle, ServerRequestState, TerminalUpdate, TurnState};
use sage_core::limits::LIMITS;

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError,
    error_info::failure_reason,
    support::{error_payload, expect_thread, text},
};
use super::{hooks::cancelled_hooks, plan};

pub(super) fn turn_completed(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let thread_id = expect_thread(adapter, params)?;
    let turn = params.object("turn").ok_or(IngressError::Malformed)?;
    let external = text(turn, "id", 512)?;
    adapter.expect_turn(external)?;
    let state = match text(turn, "status", 32)? {
        "completed" => TurnState::Completed,
        "interrupted" if adapter.stopped_by_user(external) => TurnState::Cancelled,
        "interrupted" => TurnState::Interrupted,
        "failed" => TurnState::Failed,
        _ => return Err(IngressError::Malformed),
    };
    let error = turn
        .get("error")
        .filter(|error| state == TurnState::Failed && !error.is_null());
    let mut failure_events = Vec::new();
    if let Some(error) = error {
        let error = error.as_object().ok_or(IngressError::Malformed)?;
        let message = text(error, "message", LIMITS.wire.error_bytes as usize)?;
        let payload = error_payload("codex", message, false)?;
        let id = adapter.scoped_turn(external)?;
        if !adapter.has_unretried_error(external, message) {
            failure_events.push(IncomingEvent::Error(payload));
        }
        failure_events
            .extend(failure_reason(id, error, message).map(IncomingEvent::TerminalReason));
    }
    let plan = (state == TurnState::Completed)
        .then(|| adapter.turn_plan(external))
        .flatten();
    match adapter.accept_turn_terminal(external, state)? {
        TerminalUpdate::Apply => {
            adapter.clear_command_items();
            adapter.clear_running_mcp_tools();
            let id = adapter.scoped_turn(external)?;
            let mut events = cancelled_hooks(adapter, thread_id)?;
            for request in adapter.open_permissions(external) {
                events.extend(withdrawn_question(adapter, &request)?);
            }
            if let Some(entries) = plan {
                events.push(plan::event(
                    adapter,
                    external,
                    entries,
                    ItemLifecycle::Completed,
                )?);
            }
            events.extend(failure_events);
            events.push(IncomingEvent::Turn { id, state });
            Ok(IngressDisposition::Events(events))
        }
        TerminalUpdate::NoOp => Ok(IngressDisposition::DuplicateTerminal),
        TerminalUpdate::Conflict => Err(IngressError::TerminalConflict),
    }
}

fn withdrawn_question(
    adapter: &mut CodexAdapter,
    request: &str,
) -> Result<Vec<IncomingEvent>, IngressError> {
    let bytes = adapter.cancelled_permission_response(request)?;
    let resolved = adapter.resolve_external_permission(request)?;
    let withdrawn = resolved.map(|(turn_id, external_request)| {
        let reply = bytes.map(|bytes| IncomingEvent::HostToolReply { bytes });
        let withdrawn = IncomingEvent::PermissionResolved {
            turn_id,
            external_request,
            state: ServerRequestState::Cancelled,
        };
        [withdrawn].into_iter().chain(reply)
    });
    Ok(withdrawn.into_iter().flatten().collect())
}

use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::lifecycle::{ItemLifecycle, ServerRequestState, TerminalUpdate, TurnState};

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError,
    error_info::{failure_reason, fallback_failure_reason},
    support::{error_payload, identity, shown_text, text},
};
use super::{hooks::cancelled_hooks, plan};

pub(super) fn turn_completed(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let thread_id = text(params, "threadId", 512)?;
    adapter.expect_thread(thread_id).map_err(identity)?;
    let turn = params.object("turn").ok_or(IngressError::Malformed)?;
    let external = text(turn, "id", 512)?;
    adapter.expect_turn(external).map_err(identity)?;
    let state = match text(turn, "status", 32)? {
        "completed" => TurnState::Completed,
        "interrupted" if adapter.stopped_by_user(external) => TurnState::Cancelled,
        "interrupted" => TurnState::Interrupted,
        "failed" => TurnState::Failed,
        _ => return Err(IngressError::Malformed),
    };
    let terminal_error = if state == TurnState::Failed {
        turn.get("error")
            .filter(|value| !value.is_null())
            .map(|value| {
                let error = value.as_object().ok_or(IngressError::Malformed)?;
                let message = &shown_text(
                    error,
                    "message",
                    sage_core::limits::LIMITS.wire.error_bytes as usize,
                )?;
                let payload = error_payload("codex", message, false)?;
                let id = adapter.scoped_turn(external).map_err(identity)?;
                let failure = failure_reason(id.clone(), error, message)
                    .or_else(|| fallback_failure_reason(id, message));
                Ok::<_, IngressError>((
                    (!adapter.has_unretried_error(external, message)).then_some(payload),
                    failure,
                ))
            })
            .transpose()?
    } else {
        None
    };
    let (terminal_error, failure) = terminal_error.unwrap_or_default();
    let plan = (state == TurnState::Completed)
        .then(|| adapter.turn_plan(external))
        .flatten();
    match adapter
        .accept_turn_terminal(external, state)
        .map_err(identity)?
    {
        TerminalUpdate::Apply => {
            adapter.clear_command_items();
            adapter.clear_running_mcp_tools();
            let id = adapter.scoped_turn(external).map_err(identity)?;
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
            if let Some(payload) = terminal_error {
                events.push(IncomingEvent::Error(payload));
            }
            if let Some(failure) = failure {
                events.push(IncomingEvent::TerminalReason(failure));
            }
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
    let bytes = adapter
        .cancelled_permission_response(request)
        .map_err(identity)?;
    let resolved = adapter
        .resolve_external_permission(request)
        .map_err(identity)?;
    Ok(
        resolved.map_or_else(Vec::new, |(turn_id, external_request)| {
            let withdrawn = IncomingEvent::PermissionResolved {
                turn_id,
                external_request,
                state: ServerRequestState::Cancelled,
            };
            let reply = bytes.map(|bytes| IncomingEvent::HostToolReply { bytes });
            [withdrawn].into_iter().chain(reply).collect()
        }),
    )
}

use super::*;
use crate::state::{TurnBinding, TurnStartFailure};
use sage_acp_core::{CodexMcpPage, MessageFields};
use serde::Deserialize;

pub(crate) const INVALID_REQUEST: i64 = -32600;

pub(super) fn response<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    object: &Map<String, Value>,
    mapper: &M,
) -> Result<IngressDisposition, IngressError> {
    let id = object.number("id").ok_or(IngressError::Malformed)?;
    if adapter.take_abandoned(id, |kind| kind != RequestKind::McpListRefresh) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let kind = adapter.pending_kind(id).ok_or(IngressError::Uncorrelated)?;
    let error = object.get("error");
    let result = object.get("result").filter(|_| error.is_none());
    let answer = result.and_then(Value::as_object);
    match kind {
        RequestKind::Models => {
            adapter.take_pending(id);
            Ok(match answer.and_then(|answer| parse_models(answer).ok()) {
                Some((models, next_cursor)) => IncomingEvent::Models {
                    models,
                    next_cursor,
                }
                .into(),
                None => IngressDisposition::IgnoredLate,
            })
        }
        RequestKind::SkillsList => {
            adapter.take_pending(id);
            adapter.skills_result(answer);
            Ok(IngressDisposition::IgnoredLate)
        }
        RequestKind::McpList | RequestKind::McpReload | RequestKind::McpSignIn => Ok(
            IngressDisposition::Controlled(adapter.complete_mcp(id, kind, object)),
        ),
        RequestKind::McpListRefresh => {
            adapter.take_pending(id);
            let updated = result.is_some_and(|result| CodexMcpPage::deserialize(result).is_ok());
            Ok(IncomingEvent::McpListRefreshed { updated }.into())
        }
        RequestKind::ThreadRevert => Ok(IngressDisposition::Controlled(
            adapter.complete_revert(id, error),
        )),
        RequestKind::RateLimitsRead => {
            adapter.take_pending(id);
            Ok(match error {
                Some(error) if error_code(error) == Some(INVALID_REQUEST) => {
                    IngressDisposition::UsageRefused
                }
                _ => IngressDisposition::UsageRead(answer.and_then(RateLimits::read)),
            })
        }
        RequestKind::GoalGet => {
            if error.is_some() {
                adapter.goal_get_failed(id);
            } else {
                adapter.goal_get_result(id, answer.and_then(|answer| answer.get("goal")))?;
            }
            adapter.take_pending(id);
            Ok(IngressDisposition::IgnoredLate)
        }
        RequestKind::GoalPause | RequestKind::GoalClear => {
            let applied = error.is_none() && adapter.goal_mutation_result(id, kind, result);
            if error.is_some() {
                adapter.goal_mutation_failed(id);
            }
            adapter.take_pending(id);
            Ok(if applied {
                IngressDisposition::GoalMutationApplied
            } else {
                IngressDisposition::GoalMutationRejected
            })
        }
        kind if kind.is_terminals() => {
            adapter.take_pending(id);
            Ok(IngressDisposition::Terminals(result.and_then(|result| {
                background_terminals::reply(kind, result, mapper, adapter)
            })))
        }
        _ => match error {
            Some(error) => refused(adapter, id, kind, error),
            None => accepted(adapter, id, kind, answer.ok_or(IngressError::Malformed)?),
        },
    }
}

fn error_code(error: &Value) -> Option<i64> {
    error.get("code")?.as_i64()
}

fn refused(
    adapter: &mut CodexAdapter,
    id: u64,
    kind: RequestKind,
    error: &Value,
) -> Result<IngressDisposition, IngressError> {
    let code = error_code(error);
    let message = error.text("message").unwrap_or("Codex request failed");
    if matches!(kind, RequestKind::Resume | RequestKind::Start) {
        let lower = message.to_ascii_lowercase();
        let says = |phrases: &[&str]| phrases.iter().any(|phrase| lower.contains(phrase));
        if code == Some(-32000)
            || says(&[
                "not signed in",
                "sign in",
                "sign-in",
                "login required",
                "authentication required",
                "unauthorized",
            ])
        {
            adapter.take_pending(id);
            return Err(IngressError::SignInRequired);
        }
        if kind == RequestKind::Resume
            && matches!(code, Some(INVALID_REQUEST | -32002 | -32602))
            && says(&[
                "no rollout",
                "not found",
                "unknown thread",
                "unknown session",
                "does not exist",
            ])
        {
            adapter.take_pending(id);
            return Err(IngressError::SessionNotFound);
        }
    }
    let payload = error_payload("codexRpc", message, false)?;
    if kind.starts_turn() {
        return Ok(match adapter.fail_turn_start(id)? {
            TurnStartFailure::Failed(turn) => failed_turn(payload, turn),
            TurnStartFailure::Late => IngressDisposition::DuplicateTerminal,
        });
    }
    adapter.take_pending(id);
    let error = IncomingEvent::Error(payload.clone());
    Ok(match kind {
        RequestKind::Interrupt => failed_turn(payload, adapter.fail_active_turn()?),
        RequestKind::Unsubscribe => IngressDisposition::Events(vec![
            error,
            IncomingEvent::Acknowledged {
                closes_session: false,
            },
        ]),
        RequestKind::Steer => IngressDisposition::Events(vec![
            IncomingEvent::SteerResponse {
                request_id: id,
                accepted: false,
            },
            error,
        ]),
        _ => error.into(),
    })
}

fn accepted(
    adapter: &mut CodexAdapter,
    id: u64,
    kind: RequestKind,
    result: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    if !kind.starts_turn() {
        adapter.take_pending(id);
    }
    let event = match kind {
        RequestKind::Initialize => IncomingEvent::Initialized {
            capabilities: adapter.accept_initialize(result).map_err(capability)?,
        },
        RequestKind::Start | RequestKind::Resume | RequestKind::Read => {
            return thread_opened(adapter, kind, result);
        }
        RequestKind::Compact => {
            adapter.accept_compact_response(id)?;
            return Ok(IngressDisposition::IgnoredLate);
        }
        RequestKind::TurnStart | RequestKind::Review => {
            let turn = result.object("turn").ok_or(IngressError::Malformed)?;
            let external = text(turn, "id", 512)?;
            adapter.accept_thread_access(id);
            let (id, binding) = adapter.complete_turn_start(id, external)?;
            match binding {
                TurnBinding::PreviousTerminal => return Ok(IngressDisposition::DuplicateTerminal),
                TurnBinding::Active | TurnBinding::Provisional => {
                    return Ok(IngressDisposition::IgnoredLate);
                }
                TurnBinding::NewlyActive => {}
            }
            IncomingEvent::Turn {
                id,
                state: TurnState::Sending,
            }
        }
        RequestKind::Interrupt => IncomingEvent::Acknowledged {
            closes_session: false,
        },
        RequestKind::Steer => {
            let turn_id = text(result, "turnId", 512)?;
            if !adapter.has_active_turn() || adapter.expect_turn(turn_id).is_err() {
                return Err(IngressError::Malformed);
            }
            IncomingEvent::SteerResponse {
                request_id: id,
                accepted: true,
            }
        }
        RequestKind::Unsubscribe => {
            adapter.clear_command_items();
            adapter.clear_running_mcp_tools();
            adapter.clear_running_hooks();
            IncomingEvent::Acknowledged {
                closes_session: true,
            }
        }
        _ => unreachable!("answered before ingestion"),
    };
    Ok(event.into())
}

fn thread_opened(
    adapter: &mut CodexAdapter,
    kind: RequestKind,
    result: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let thread = result.object("thread").ok_or(IngressError::Malformed)?;
    let external = text(thread, "id", 512)?;
    let id = adapter.bind_thread(external)?;
    let mut events = vec![if kind == RequestKind::Read {
        IncomingEvent::SessionLoaded { id }
    } else {
        let mode = result
            .object("collaborationMode")
            .and_then(|collaboration| collaboration.text("mode"));
        adapter.adopt_thread_plans(mode == Some("plan"));
        let named = |key| RequiredText::new(key, result.text(key)?).ok();
        IncomingEvent::SessionReady {
            id,
            current_model: named("model"),
            current_effort: named("reasoningEffort"),
        }
    }];
    if adapter.take_browser_mcp_failure_for_thread(external) {
        events.push(browser_mcp_unavailable()?);
    }
    let notices = adapter.take_session_notices();
    let session = adapter.thread_session_id(external)?;
    events.extend(notices.into_iter().map(|event| IncomingEvent::Session {
        id: session.clone(),
        event,
    }));
    Ok(IngressDisposition::Events(events))
}

pub(super) fn browser_mcp_unavailable() -> Result<IncomingEvent, IngressError> {
    let mut payload = error_payload(
        "browserMcpUnavailable",
        "Browser tools are unavailable for this Codex chat. You can continue chatting, but browser actions will not work until a new chat starts with a working browser helper.",
        false,
    )?;
    if let sage_acp_protocol::intent::NormalizedPayload::Error { kind, .. } = &mut payload {
        *kind = Some(sage_acp_protocol::intent::ErrorKind::Notice);
    }
    Ok(IncomingEvent::Error(payload))
}

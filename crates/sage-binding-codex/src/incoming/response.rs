use super::*;
use crate::state::{TurnBinding, TurnStartFailure};

pub(crate) const INVALID_REQUEST: i64 = -32600;

pub(super) fn response<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    object: &Map<String, Value>,
    mapper: &M,
) -> Result<IngressDisposition, IngressError> {
    let id = object
        .get("id")
        .and_then(Value::as_u64)
        .ok_or(IngressError::Malformed)?;
    if adapter.take_rate_limits_tombstone(id)
        || adapter.take_terminals_tombstone(id)
        || adapter.take_mcp_tombstone(id)
    {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let kind = adapter.pending_kind(id).ok_or(IngressError::Uncorrelated)?;
    if kind == RequestKind::Models {
        let removed = adapter.take_pending(id);
        debug_assert_eq!(removed, Some(kind));
        return Ok(
            match object
                .get("result")
                .and_then(Value::as_object)
                .filter(|_| !object.contains_key("error"))
                .and_then(|result| parse_models(result).ok())
            {
                Some((models, next_cursor)) => IncomingEvent::Models {
                    models,
                    next_cursor,
                }
                .into(),
                None => IngressDisposition::IgnoredLate,
            },
        );
    }
    if kind == RequestKind::SkillsList {
        adapter.take_pending(id);
        let result = object.get("result").and_then(Value::as_object);
        adapter.skills_result(result.filter(|_| !object.contains_key("error")));
        return Ok(IngressDisposition::IgnoredLate);
    }
    if matches!(
        kind,
        RequestKind::McpList | RequestKind::McpReload | RequestKind::McpSignIn
    ) {
        return Ok(IngressDisposition::Controlled(
            adapter.complete_mcp(id, kind, object),
        ));
    }
    if kind == RequestKind::McpListRefresh {
        return Ok(IngressDisposition::Events(vec![
            adapter.finish_mcp_refresh(id, object),
        ]));
    }
    if kind == RequestKind::ThreadRevert {
        let error = object.get("error");
        return Ok(IngressDisposition::Controlled(
            adapter.complete_revert(id, error),
        ));
    }
    if kind == RequestKind::RateLimitsRead {
        adapter.take_pending(id);
        if let Some(error) = object.get("error") {
            return Ok(
                if error.get("code").and_then(Value::as_i64) == Some(INVALID_REQUEST) {
                    IngressDisposition::UsageRefused
                } else {
                    IngressDisposition::UsageRead(None)
                },
            );
        }
        return Ok(IngressDisposition::UsageRead(
            object
                .get("result")
                .and_then(Value::as_object)
                .and_then(super::rate_limits::RateLimits::read),
        ));
    }
    if kind.is_terminals() {
        adapter.take_pending(id);
        return Ok(IngressDisposition::Terminals(
            object
                .get("result")
                .filter(|_| !object.contains_key("error"))
                .and_then(|result| {
                    super::background_terminals::reply(kind, result, mapper, adapter)
                }),
        ));
    }
    if let Some(error) = object.get("error") {
        if matches!(
            kind,
            RequestKind::GoalGet | RequestKind::GoalPause | RequestKind::GoalClear
        ) {
            let _ = error;
            if kind == RequestKind::GoalGet {
                adapter.goal_get_failed(id);
            } else {
                adapter.goal_mutation_failed(id);
            }
            let removed = adapter.take_pending(id);
            debug_assert_eq!(removed, Some(kind));
            return Ok(if kind == RequestKind::GoalGet {
                IngressDisposition::IgnoredLate
            } else {
                IngressDisposition::GoalMutationRejected
            });
        }
        let code = error.get("code").and_then(Value::as_i64);
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Codex request failed");
        if matches!(kind, RequestKind::Resume | RequestKind::Start) {
            let lower = message.to_ascii_lowercase();
            let auth_refusal = code == Some(-32000)
                || lower.contains("not signed in")
                || lower.contains("sign in")
                || lower.contains("sign-in")
                || lower.contains("login required")
                || lower.contains("authentication required")
                || lower.contains("unauthorized");
            if auth_refusal {
                adapter.take_pending(id);
                return Err(IngressError::SignInRequired);
            }
            if kind == RequestKind::Resume
                && matches!(code, Some(INVALID_REQUEST | -32002 | -32602))
                && (lower.contains("no rollout")
                    || lower.contains("not found")
                    || lower.contains("unknown thread")
                    || lower.contains("unknown session")
                    || lower.contains("does not exist"))
            {
                adapter.take_pending(id);
                return Err(IngressError::SessionNotFound);
            }
        }
        let payload = error_payload("codexRpc", message, false)?;
        if !kind.starts_turn() {
            let removed = adapter.take_pending(id);
            debug_assert_eq!(removed, Some(kind));
        }
        return match kind {
            RequestKind::TurnStart | RequestKind::Review | RequestKind::Compact => {
                match adapter.fail_turn_start(id).map_err(identity)? {
                    TurnStartFailure::Failed(turn) => Ok(IngressDisposition::Events(vec![
                        IncomingEvent::Error(payload),
                        IncomingEvent::Turn {
                            id: turn,
                            state: TurnState::Failed,
                        },
                    ])),
                    TurnStartFailure::Late => Ok(IngressDisposition::DuplicateTerminal),
                }
            }
            RequestKind::Interrupt => {
                let turn = adapter.fail_interrupt().map_err(identity)?;
                Ok(IngressDisposition::Events(vec![
                    IncomingEvent::Error(payload),
                    IncomingEvent::Turn {
                        id: turn,
                        state: TurnState::Failed,
                    },
                ]))
            }
            RequestKind::Unsubscribe => Ok(IngressDisposition::Events(vec![
                IncomingEvent::Error(payload),
                IncomingEvent::Acknowledged {
                    closes_session: false,
                },
            ])),
            RequestKind::Steer => Ok(IngressDisposition::Events(vec![
                IncomingEvent::SteerResponse {
                    request_id: id,
                    accepted: false,
                },
                IncomingEvent::Error(payload),
            ])),
            _ => Ok(IncomingEvent::Error(payload).into()),
        };
    }
    if kind == RequestKind::GoalGet {
        let result = object.get("result").and_then(Value::as_object);
        adapter
            .goal_get_result(id, result.and_then(|result| result.get("goal")))
            .map_err(|_| IngressError::Malformed)?;
        let removed = adapter.take_pending(id);
        debug_assert_eq!(removed, Some(kind));
        return Ok(IngressDisposition::IgnoredLate);
    }
    if matches!(kind, RequestKind::GoalPause | RequestKind::GoalClear) {
        let accepted = adapter.goal_mutation_result(id, kind, object.get("result"));
        let removed = adapter.take_pending(id);
        debug_assert_eq!(removed, Some(kind));
        return Ok(if accepted {
            IngressDisposition::GoalMutationApplied
        } else {
            IngressDisposition::GoalMutationRejected
        });
    }
    let result = object
        .get("result")
        .and_then(Value::as_object)
        .ok_or(IngressError::Malformed)?;
    if !kind.starts_turn() {
        let removed = adapter.take_pending(id);
        debug_assert_eq!(removed, Some(kind));
    }
    let event = match kind {
        RequestKind::Initialize => IncomingEvent::Initialized {
            capabilities: adapter.accept_initialize(result).map_err(capability)?,
        },
        RequestKind::Start | RequestKind::Resume => {
            let thread = result
                .get("thread")
                .and_then(Value::as_object)
                .ok_or(IngressError::Malformed)?;
            let external = text(thread, "id", 512)?;
            let id = adapter.bind_thread(external).map_err(identity)?;
            adapter.adopt_thread_plans(
                result
                    .get("collaborationMode")
                    .and_then(|collaboration| collaboration.get("mode"))
                    .and_then(Value::as_str)
                    == Some("plan"),
            );
            let current_model = result
                .get("model")
                .and_then(Value::as_str)
                .and_then(|value| RequiredText::new("model", value.to_owned()).ok());
            let current_effort = result
                .get("reasoningEffort")
                .and_then(Value::as_str)
                .and_then(|value| RequiredText::new("reasoningEffort", value.to_owned()).ok());
            IncomingEvent::SessionReady {
                id,
                current_model,
                current_effort,
            }
        }
        RequestKind::Read => {
            let thread = result
                .get("thread")
                .and_then(Value::as_object)
                .ok_or(IngressError::Malformed)?;
            let external = text(thread, "id", 512)?;
            let id = adapter.bind_thread(external).map_err(identity)?;
            IncomingEvent::SessionLoaded { id }
        }
        RequestKind::Compact => {
            adapter.accept_compact_response(id).map_err(identity)?;
            return Ok(IngressDisposition::IgnoredLate);
        }
        RequestKind::TurnStart | RequestKind::Review => {
            let turn = result
                .get("turn")
                .and_then(Value::as_object)
                .ok_or(IngressError::Malformed)?;
            let external = text(turn, "id", 512)?;
            adapter.accept_thread_access(id);
            let (id, binding) = adapter
                .complete_turn_start(id, external)
                .map_err(identity)?;
            match binding {
                TurnBinding::PreviousTerminal => {
                    return Ok(IngressDisposition::DuplicateTerminal);
                }
                TurnBinding::Active => {
                    return Ok(IngressDisposition::IgnoredLate);
                }
                TurnBinding::Provisional => {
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
        RequestKind::Models
        | RequestKind::GoalGet
        | RequestKind::GoalPause
        | RequestKind::GoalClear
        | RequestKind::TurnsList
        | RequestKind::SessionList
        | RequestKind::Fork
        | RequestKind::ForkArchive
        | RequestKind::ForkUnarchive
        | RequestKind::ForkDelete
        | RequestKind::RateLimitsRead
        | RequestKind::TerminalsList
        | RequestKind::TerminalsStop
        | RequestKind::TerminalsStopAll
        | RequestKind::SkillsList
        | RequestKind::ThreadRevert
        | RequestKind::McpList
        | RequestKind::McpListRefresh
        | RequestKind::McpReload
        | RequestKind::McpSignIn => {
            unreachable!("handled above")
        }
    };
    if matches!(
        kind,
        RequestKind::Start | RequestKind::Resume | RequestKind::Read
    ) {
        let external = result
            .get("thread")
            .and_then(Value::as_object)
            .and_then(|thread| thread.get("id"))
            .and_then(Value::as_str)
            .ok_or(IngressError::Malformed)?;
        let mut events = vec![event];
        if adapter.take_browser_mcp_failure_for_thread(external) {
            events.push(browser_mcp_unavailable()?);
        }
        let notices = adapter.take_session_notices();
        if !notices.is_empty() {
            let session = adapter.thread_session_id(external).map_err(identity)?;
            events.extend(notices.into_iter().map(|event| IncomingEvent::Session {
                id: session.clone(),
                event,
            }));
        }
        return Ok(IngressDisposition::Events(events));
    }
    Ok(event.into())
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

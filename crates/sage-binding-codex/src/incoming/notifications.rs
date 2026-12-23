use serde_json::{Map, Value};

use sage_acp_protocol::intent::session_event::SessionNoticeLevel;
use sage_acp_protocol::lifecycle::{ItemLifecycle, ServerRequestState, TurnState};

use super::super::state::{AdapterError, TurnStartFailure, TurnStartedRejection};
use super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ResourceMapper, normalize_item,
    record_unprojected,
    support::{
        error_payload, expect_thread_and_turn, identity, parse_turn_spend, parse_usage,
        request_id_text, started_turn_id, text,
    },
};

mod approval_review;
mod child_thread;
pub(super) use child_thread::item_event as child_item_event;
pub(super) use child_thread::note_files_to_approve as note_child_files_to_approve;
pub(super) use child_thread::turn_completed as child_turn_completed;
mod compaction;
mod deltas;
mod hooks;
use hooks::{HookPhase, hook_run};
mod items;
use items::item_event;
mod mcp_progress;
use mcp_progress::mcp_tool_progress;
mod notices;
mod plan;
mod provisional;
mod session;
mod settings;
mod status_line;
mod turn_terminal;
use deltas::{DeltaKind, command_output_delta, delta_event, summary_part_added};
use plan::structured_plan;
use turn_terminal::turn_completed;

pub(super) fn notification<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    method: &str,
    params: &Map<String, Value>,
    mapper: &M,
    declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
) -> Result<IngressDisposition, IngressError> {
    match method {
        "thread/started" => {
            let thread = params
                .get("thread")
                .and_then(Value::as_object)
                .ok_or(IngressError::Malformed)?;
            adapter
                .accept_thread_started(text(thread, "id", 512)?)
                .map_err(identity)?;
            Ok(IngressDisposition::IgnoredLate)
        }
        "remoteControl/status/changed" => {
            let valid = text(params, "installationId", 512).is_ok()
                && text(params, "serverName", 512).is_ok()
                && matches!(
                    text(params, "status", 32).ok(),
                    Some("disabled" | "enabled")
                );
            if !valid {
                record_unprojected("remoteControl/status/changed");
            }
            Ok(IngressDisposition::IgnoredLate)
        }
        "skills/changed" => {
            adapter.skills_changed();
            Ok(IngressDisposition::IgnoredLate)
        }
        "account/updated" => Ok(IngressDisposition::UsageReset),
        "account/rateLimits/updated" => Ok(match super::rate_limits::pushed_bucket(params) {
            Some(bucket) => {
                adapter.rate_limits_pushed();
                IngressDisposition::UsageUpdated(bucket)
            }
            None => IngressDisposition::IgnoredLate,
        }),
        "thread/status/changed" => {
            let Some(status) = params.get("status").and_then(Value::as_object) else {
                record_unprojected("thread/status/changed");
                return Ok(IngressDisposition::IgnoredLate);
            };
            match text(status, "type", 32).ok() {
                Some("idle" | "notLoaded") => Ok(IngressDisposition::IgnoredLate),
                Some("active") => {
                    let valid_flags = status
                        .get("activeFlags")
                        .and_then(Value::as_array)
                        .is_some_and(|flags| {
                            flags.len() <= 32
                                && flags.iter().all(|flag| {
                                    flag.as_str()
                                        .is_some_and(|value| !value.is_empty() && value.len() <= 64)
                                })
                        });
                    if !valid_flags {
                        record_unprojected("thread/status/changed");
                    }
                    Ok(IngressDisposition::IgnoredLate)
                }
                Some("systemError") => {
                    let thread = text(params, "threadId", 512)?;
                    adapter.expect_thread(thread).map_err(identity)?;
                    if adapter.has_active_turn() {
                        return Ok(IngressDisposition::IgnoredLate);
                    }
                    let payload = error_payload(
                        "codex",
                        "Codex reported a system error while starting the turn. Check the selected model or harness connection, then retry.",
                        false,
                    )?;
                    match adapter.fail_pending_turn_start().map_err(identity)? {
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
                _ => {
                    record_unprojected("thread/status/changed");
                    Ok(IngressDisposition::IgnoredLate)
                }
            }
        }
        "thread/goal/cleared" => {
            adapter
                .expect_thread(text(params, "threadId", 512)?)
                .map_err(identity)?;
            adapter.goal_cleared();
            Ok(IngressDisposition::IgnoredLate)
        }
        "mcpServer/oauthLogin/completed" => notices::mcp_oauth_completed(adapter, params),
        "mcpServer/startupStatus/updated" => {
            let (Ok(name), Ok(thread)) = (text(params, "name", 512), text(params, "threadId", 512))
            else {
                record_unprojected("mcpServer/startupStatus/updated");
                return Ok(IngressDisposition::IgnoredLate);
            };
            match text(params, "status", 32).ok() {
                Some("starting" | "ready" | "cancelled") => {}
                Some("failed")
                    if name != "sage-browser"
                        || params.get("failureReason").and_then(Value::as_str)
                            == Some(notices::REAUTHENTICATION_REQUIRED) =>
                {
                    return notices::mcp_startup_failed(adapter, params, name, thread);
                }
                Some("failed") if name == "sage-browser" => {
                    if !adapter.has_bound_thread() {
                        adapter.buffer_browser_mcp_failure(thread);
                        return Ok(IngressDisposition::IgnoredLate);
                    }
                    adapter.expect_thread(thread).map_err(identity)?;
                    if !adapter.has_active_turn() {
                        adapter.buffer_browser_mcp_failure(thread);
                        return Ok(IngressDisposition::IgnoredLate);
                    }
                    if !adapter.mark_browser_mcp_failure_reported() {
                        return Ok(IngressDisposition::IgnoredLate);
                    }
                    return Ok(super::browser_mcp_unavailable()?.into());
                }
                _ => {
                    record_unprojected("mcpServer/startupStatus/updated");
                    return Ok(IngressDisposition::IgnoredLate);
                }
            }
            Ok(IngressDisposition::IgnoredLate)
        }
        "turn/started" => {
            let thread = text(params, "threadId", 512)?;
            if let Err(error) = adapter.expect_thread(thread) {
                return Err(turn_started_rejection(adapter, error));
            }
            let turn = params
                .get("turn")
                .and_then(Value::as_object)
                .ok_or(IngressError::Malformed)?;
            let turn_id = started_turn_id(turn, |root| adapter.root_names_turn(root))?;
            match adapter.announce_native_turn(turn_id) {
                Ok(Some(session)) => return Ok(IngressDisposition::HarnessTurnStarted(session)),
                Ok(None) => {}
                Err(error) => return Err(turn_started_rejection(adapter, error)),
            }
            let (id, binding) = match adapter.observe_turn_started(turn_id) {
                Ok(value) => value,
                Err(error) => return Err(turn_started_rejection(adapter, error)),
            };
            if binding == super::super::state::TurnBinding::PreviousTerminal {
                return Ok(IngressDisposition::IgnoredLate);
            }
            if binding == super::super::state::TurnBinding::Provisional {
                return Ok(IngressDisposition::IgnoredLate);
            }
            let mut events = vec![IncomingEvent::Turn {
                id,
                state: TurnState::Running,
            }];
            if adapter.take_browser_mcp_failure_for_thread(thread) {
                events.push(super::browser_mcp_unavailable()?);
            }
            if adapter.take_refused_edits() {
                events.push(IncomingEvent::Session {
                    id: adapter.thread_session_id(thread).map_err(identity)?,
                    event: notices::notice(
                        SessionNoticeLevel::Warning,
                        "codex sandbox",
                        sage_acp_core::CODEX_REFUSES_EDITS.into(),
                    )?,
                });
            }
            Ok(IngressDisposition::Events(events))
        }
        "turn/completed" => turn_completed(adapter, params),
        "item/started" => item_event(
            adapter,
            params,
            ItemLifecycle::Started,
            mapper,
            declarations,
        ),
        "item/completed" => item_event(
            adapter,
            params,
            ItemLifecycle::Completed,
            mapper,
            declarations,
        ),
        "item/commandExecution/outputDelta" => command_output_delta(adapter, params),
        "item/mcpToolCall/progress" => mcp_tool_progress(adapter, params),
        "hook/started" => hook_run(adapter, params, HookPhase::Started),
        "hook/completed" => hook_run(adapter, params, HookPhase::Completed),
        "item/agentMessage/delta" => delta_event(adapter, params, DeltaKind::Text, None),
        "item/reasoning/summaryTextDelta" => delta_event(adapter, params, DeltaKind::Thought, None),
        "item/reasoning/textDelta" => {
            expect_thread_and_turn(adapter, params)?;
            Ok(IngressDisposition::DroppedRawReasoning)
        }
        "item/reasoning/summaryPartAdded" => summary_part_added(adapter, params),
        "item/plan/delta" => delta_event(adapter, params, DeltaKind::Plan, None),
        "turn/plan/updated" => structured_plan(adapter, params),
        "thread/name/updated" => session::thread_name_updated(adapter, params),
        "thread/goal/updated" => {
            adapter
                .expect_thread(text(params, "threadId", 512)?)
                .map_err(identity)?;
            if adapter.goal_supported() {
                adapter.goal_updated(params.get("goal").unwrap_or(&Value::Null));
            } else {
                record_unprojected(method);
            }
            Ok(IngressDisposition::IgnoredLate)
        }
        "serverRequest/resolved" => server_request_resolved(adapter, params),
        "thread/tokenUsage/updated" => {
            let thread = text(params, "threadId", 512)?;
            adapter.expect_thread(thread).map_err(identity)?;
            let turn = text(params, "turnId", 512)?;
            if adapter.expect_turn(turn).is_err() {
                if !adapter.has_active_turn() {
                    return Ok(IngressDisposition::IgnoredLate);
                }
                return Err(IngressError::Identity);
            }
            let Ok(payload) = parse_usage(params) else {
                record_unprojected("thread/tokenUsage/updated");
                return Ok(IngressDisposition::IgnoredLate);
            };
            let turn_id = adapter.scoped_turn(turn).map_err(identity)?;
            let mut events = vec![IncomingEvent::Usage {
                turn_id: turn_id.clone(),
                payload,
            }];
            if let Some(spend) = parse_turn_spend(adapter, turn, params) {
                events.push(IncomingEvent::TurnSpend { turn_id, spend });
            }
            Ok(IngressDisposition::Events(events))
        }
        "error" => {
            let turn = expect_thread_and_turn(adapter, params)?;
            let will_retry = params
                .get("willRetry")
                .and_then(Value::as_bool)
                .ok_or(IngressError::Malformed)?;
            let error = params
                .get("error")
                .and_then(Value::as_object)
                .ok_or(IngressError::Malformed)?;
            let message = text(
                error,
                "message",
                sage_core::limits::LIMITS.wire.error_bytes as usize,
            )?;
            let payload = error_payload("codex", message, will_retry)?;
            if !will_retry {
                adapter
                    .remember_unretried_error(turn, message)
                    .map_err(identity)?;
            }
            Ok(IncomingEvent::Error(payload).into())
        }
        "warning" => notices::warning(adapter, params),
        "guardianWarning" => notices::guardian_warning(adapter, params),
        "configWarning" => notices::config_warning(adapter, params),
        "deprecationNotice" => notices::deprecation_notice(adapter, params),
        "model/rerouted" => notices::model_rerouted(adapter, params),
        "model/verification" => notices::model_verification(adapter, params),
        "model/safetyBuffering/updated" => notices::model_safety_buffering(adapter, params),
        "turn/moderationMetadata" => {
            notices::informational_session(adapter, params).map(|_| IngressDisposition::IgnoredLate)
        }
        "modelProvider/authRecoveryStarted" => notices::auth_recovery(adapter, params, true),
        "modelProvider/authRecoveryCompleted" => notices::auth_recovery(adapter, params, false),
        "windows/worldWritableWarning" => notices::world_writable_warning(adapter, params),
        "item/autoApprovalReview/completed" => approval_review::approval_review(adapter, params),
        "thread/compacted" => compaction::thread_compacted(adapter, params),
        "thread/settings/updated" => settings::thread_settings_updated(adapter, params),
        // Additive Codex 0.177+ informational streaming previews and workspace metadata; absorb without warning.
        "thread/sample/textDelta"
        | "thread/search/partial"
        | "thread/readState/changed"
        | "thread/section/changed"
        | "thread/attachment/updated"
        | "thread/prediction/updated"
        | "thread/queue/changed"
        | "thread/environment/connected"
        | "thread/environment/disconnected"
        | "thread/project/updated"
        | "project/changed"
        | "app/list/updated"
        | "account/gatewayOAuth/changed"
        | "mcpServer/event/stream/notification"
        | "item/commandExecution/terminalInteraction"
        | "item/fileChange/patchUpdated"
        | "item/autoApprovalReview/started"
        | "autoApprovalReview/strictReviewRequired" => Ok(IngressDisposition::IgnoredLate),
        other => {
            record_unprojected(other);
            Ok(IngressDisposition::IgnoredLate)
        }
    }
}

fn server_request_resolved(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let thread = text(params, "threadId", 512)?;
    if !adapter.ignore_unbound_thread_notification(thread) {
        adapter.expect_thread(thread).map_err(identity)?;
    }
    let request_id = request_id_text(params.get("requestId").ok_or(IngressError::Malformed)?)?;
    match adapter
        .resolve_external_permission(&request_id)
        .map_err(identity)?
    {
        Some((turn_id, external_request)) => Ok(IncomingEvent::PermissionResolved {
            turn_id,
            external_request,
            state: ServerRequestState::Cancelled,
        }
        .into()),
        None => Ok(IngressDisposition::IgnoredLate),
    }
}

fn turn_started_rejection(adapter: &CodexAdapter, error: AdapterError) -> IngressError {
    let reason = TurnStartedRejection::from_adapter_error(&error);
    if super::reports_diagnostics() {
        tracing::warn!(
            acp_turn_started_rejection = reason.as_str(),
            active_turn = adapter.has_active_turn(),
            pending_turn_start = adapter.has_pending_turn_start(),
            previous_turn = adapter.has_previous_turn(),
            "Codex turn/started rejected by adapter state"
        );
    }
    match error {
        AdapterError::Ingress(IngressError::TurnAccessRefused) => IngressError::TurnAccessRefused,
        error => identity(error),
    }
}

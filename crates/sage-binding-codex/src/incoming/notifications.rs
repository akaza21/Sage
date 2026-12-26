use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::intent::session_event::SessionNoticeLevel;
use sage_acp_protocol::lifecycle::{ItemLifecycle, ServerRequestState, TurnState};
use sage_core::limits::LIMITS;

use super::super::state::{AdapterError, TurnBinding, TurnStartFailure, TurnStartedRejection};
use super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ResourceMapper, failed_turn,
    normalize_item,
    support::{
        error_payload, expect_thread, expect_thread_and_turn, parse_usage, request_id_text,
        started_turn_id, text,
    },
    unprojected,
};

mod approval_review;
mod child_thread;
pub(super) use child_thread::CHILD_ITEM_KINDS;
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
            let thread = params.object("thread").ok_or(IngressError::Malformed)?;
            adapter.accept_thread_started(text(thread, "id", 512)?)?;
            Ok(IngressDisposition::IgnoredLate)
        }
        "remoteControl/status/changed" => {
            let named = ["installationId", "serverName"]
                .iter()
                .all(|key| text(params, key, 512).is_ok());
            if named && matches!(params.text("status"), Some("disabled" | "enabled")) {
                Ok(IngressDisposition::IgnoredLate)
            } else {
                unprojected(method)
            }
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
        "thread/status/changed" => thread_status(adapter, params),
        "thread/goal/cleared" => {
            expect_thread(adapter, params)?;
            adapter.goal_cleared();
            Ok(IngressDisposition::IgnoredLate)
        }
        "mcpServer/oauthLogin/completed" => notices::mcp_oauth_completed(adapter, params),
        "mcpServer/startupStatus/updated" => mcp_startup_status(adapter, params),
        "turn/started" => turn_started(adapter, params),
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
        "thread/name/updated" => {
            let Ok(thread) = text(params, "threadId", 512) else {
                return unprojected(method);
            };
            if adapter.has_bound_thread() {
                adapter.expect_thread(thread)?;
            }
            // W56-P3-7: Sage owns chat titles from the first user message via one shared TitleScheduler;
            // ignore unsolicited harness thread-name pushes so Codex never overwrites Sage's title.
            match params.get("threadName") {
                None | Some(Value::Null | Value::String(_)) => Ok(IngressDisposition::IgnoredLate),
                Some(_) => unprojected(method),
            }
        }
        "thread/goal/updated" => {
            expect_thread(adapter, params)?;
            if !adapter.goal_supported() {
                return unprojected(method);
            }
            adapter.goal_updated(params.get("goal").unwrap_or(&Value::Null));
            Ok(IngressDisposition::IgnoredLate)
        }
        "serverRequest/resolved" => server_request_resolved(adapter, params),
        "thread/tokenUsage/updated" => {
            expect_thread(adapter, params)?;
            let turn = text(params, "turnId", 512)?;
            if !adapter.has_active_turn() && adapter.expect_turn(turn).is_err() {
                return Ok(IngressDisposition::IgnoredLate);
            }
            let turn_id = adapter.scoped_turn(turn)?;
            let Some(payload) = parse_usage(params) else {
                return unprojected(method);
            };
            let mut events = vec![IncomingEvent::Usage {
                turn_id: turn_id.clone(),
                payload,
            }];
            events.extend(
                adapter
                    .turn_spend(turn, params)
                    .map(|spend| IncomingEvent::TurnSpend { turn_id, spend }),
            );
            Ok(IngressDisposition::Events(events))
        }
        "error" => {
            let turn = expect_thread_and_turn(adapter, params)?;
            let will_retry = params.flag("willRetry").ok_or(IngressError::Malformed)?;
            let error = params.object("error").ok_or(IngressError::Malformed)?;
            let message = text(error, "message", LIMITS.wire.error_bytes as usize)?;
            let payload = error_payload("codex", message, will_retry)?;
            if !will_retry {
                adapter.remember_unretried_error(turn, message)?;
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
        other => unprojected(other),
    }
}

fn thread_status(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let status = params.object("status");
    let valid_flag = |flag: &Value| {
        flag.as_str()
            .is_some_and(|flag| (1..=64).contains(&flag.len()))
    };
    match status.and_then(|status| status.text("type")) {
        Some("idle" | "notLoaded") => Ok(IngressDisposition::IgnoredLate),
        Some("active")
            if status
                .and_then(|status| status.list("activeFlags"))
                .is_some_and(|flags| flags.len() <= 32 && flags.iter().all(valid_flag)) =>
        {
            Ok(IngressDisposition::IgnoredLate)
        }
        Some("systemError") => {
            expect_thread(adapter, params)?;
            if adapter.has_active_turn() {
                return Ok(IngressDisposition::IgnoredLate);
            }
            let payload = error_payload(
                "codex",
                "Codex reported a system error while starting the turn. Check the selected model or harness connection, then retry.",
                false,
            )?;
            Ok(match adapter.fail_pending_turn_start()? {
                TurnStartFailure::Failed(turn) => failed_turn(payload, turn),
                TurnStartFailure::Late => IngressDisposition::DuplicateTerminal,
            })
        }
        _ => unprojected("thread/status/changed"),
    }
}

fn mcp_startup_status(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    const METHOD: &str = "mcpServer/startupStatus/updated";
    let (Ok(name), Ok(thread)) = (text(params, "name", 512), text(params, "threadId", 512)) else {
        return unprojected(METHOD);
    };
    match params.text("status") {
        Some("starting" | "ready" | "cancelled") => return Ok(IngressDisposition::IgnoredLate),
        Some("failed") => {}
        _ => return unprojected(METHOD),
    }
    if name != "sage-browser"
        || params.text("failureReason") == Some(notices::REAUTHENTICATION_REQUIRED)
    {
        return notices::mcp_startup_failed(adapter, params, name, thread);
    }
    if adapter.has_bound_thread() {
        adapter.expect_thread(thread)?;
    }
    if !adapter.has_bound_thread() || !adapter.has_active_turn() {
        adapter.buffer_browser_mcp_failure(thread);
    } else if adapter.mark_browser_mcp_failure_reported() {
        return Ok(super::browser_mcp_unavailable()?.into());
    }
    Ok(IngressDisposition::IgnoredLate)
}

fn turn_started(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let thread = text(params, "threadId", 512)?;
    adapter
        .expect_thread(thread)
        .map_err(|error| turn_started_rejection(adapter, error))?;
    let turn = params.object("turn").ok_or(IngressError::Malformed)?;
    let turn_id = started_turn_id(turn, |root| adapter.root_names_turn(root))?;
    if let Some(session) = adapter
        .announce_native_turn(turn_id)
        .map_err(|error| turn_started_rejection(adapter, error))?
    {
        return Ok(IngressDisposition::HarnessTurnStarted(session));
    }
    let (id, binding) = adapter
        .observe_turn_started(turn_id)
        .map_err(|error| turn_started_rejection(adapter, error))?;
    if matches!(
        binding,
        TurnBinding::PreviousTerminal | TurnBinding::Provisional
    ) {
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
            id: adapter.thread_session_id(thread)?,
            event: notices::notice(
                SessionNoticeLevel::Warning,
                "codex sandbox",
                sage_acp_core::CODEX_REFUSES_EDITS.into(),
            )?,
        });
    }
    Ok(IngressDisposition::Events(events))
}

fn server_request_resolved(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let thread = text(params, "threadId", 512)?;
    if !adapter.ignore_unbound_thread_notification(thread) {
        adapter.expect_thread(thread)?;
    }
    let request_id = request_id_text(params.get("requestId").ok_or(IngressError::Malformed)?)?;
    Ok(match adapter.resolve_external_permission(&request_id)? {
        Some((turn_id, external_request)) => IncomingEvent::PermissionResolved {
            turn_id,
            external_request,
            state: ServerRequestState::Cancelled,
        }
        .into(),
        None => IngressDisposition::IgnoredLate,
    })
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
        error => error.into(),
    }
}

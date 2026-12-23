use std::fmt::Write as _;

use serde_json::{Map, Value};

use crate::state::{ScopedExternalId, WarningKind};
use sage_acp_core::{clip_display as clip, neutralized};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::session_event::{
        SESSION_NOTICE_TEXT_BYTES, SessionNotice, SessionNoticeLevel, SessionScopedEvent,
    },
};

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, record_unprojected,
    support::{identity, sanitize, text},
};

mod mcp;
pub(super) use mcp::{mcp_oauth_completed, mcp_startup_failed};

const ID_BYTES: usize = 512;
const MODEL_BYTES: usize = 512;
const PART_BYTES: usize = 448;
const FILE_NAME_BYTES: usize = 96;
const SAMPLE_FOLDERS: usize = 3;
const REVIEW_TIMED_OUT: &str =
    "Automatic approval review timed out while evaluating the requested approval.";

pub(super) fn warning(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let thread = match params.get("threadId") {
        None | Some(Value::Null) => None,
        Some(_) => match text(params, "threadId", ID_BYTES) {
            Ok(thread) => Some(thread),
            Err(_) => {
                record_unprojected("warning");
                return Ok(IngressDisposition::IgnoredLate);
            }
        },
    };
    let Some(message) = human(params, "message") else {
        record_unprojected("warning");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let mut notice = notice(
        SessionNoticeLevel::Warning,
        "codex",
        format!("Codex warning: {message}"),
    )?;
    if ignored_settings_warning(&message) {
        notice = diagnostic(notice);
    }
    if thread.is_some() && adapter.bound_thread_id().is_none() {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let session = thread
        .map(|thread| adapter.thread_session_id(thread).map_err(identity))
        .transpose()?;
    if !adapter.note_warning(WarningKind::Generic, &message) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    match session {
        None => thread_less(adapter, notice),
        Some(session) => single(session, notice),
    }
}

fn ignored_settings_warning(message: &str) -> bool {
    let Some((count, rest)) = message
        .strip_prefix("Codex is ignoring ")
        .and_then(|text| text.split_once(' '))
    else {
        return false;
    };
    !count.is_empty()
        && count.bytes().all(|byte| byte.is_ascii_digit())
        && matches!(
            rest.lines().next(),
            Some(
                "unrecognized configuration setting. Check for typos or deprecated settings."
                    | "unrecognized configuration settings. Check for typos or deprecated settings."
            )
        )
}

pub(super) const REAUTHENTICATION_REQUIRED: &str = "reauthenticationRequired";

pub(super) fn guardian_warning(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Ok(thread) = text(params, "threadId", ID_BYTES) else {
        record_unprojected("guardianWarning");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let Some(message) = human(params, "message") else {
        record_unprojected("guardianWarning");
        return Ok(IngressDisposition::IgnoredLate);
    };
    if message.starts_with("Automatic approval review ") && message.contains(" (risk: ")
        || message == REVIEW_TIMED_OUT
    {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let notice = notice(
        SessionNoticeLevel::Warning,
        "codex approval reviewer",
        format!("Codex approval reviewer warning: {message}"),
    )?;
    if adapter.bound_thread_id().is_none() {
        return Ok(IngressDisposition::IgnoredLate);
    }
    single(adapter.thread_session_id(thread).map_err(identity)?, notice)
}

pub(super) fn config_warning(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Some(summary) = human(params, "summary") else {
        record_unprojected("configWarning");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let mut message = format!("Codex configuration problem: {summary}");
    if let Some(name) = text(params, "path", usize::MAX).ok().and_then(file_name) {
        let _ = write!(message, "\nIn {name}");
        if let Some(line) = start_line(params) {
            let _ = write!(message, ", line {line}");
        }
    }
    let details = human(params, "details");
    if let Some(details) = &details {
        let _ = write!(message, "\n{details}");
    }
    let notice = diagnostic(notice(
        SessionNoticeLevel::Warning,
        "codex config",
        message,
    )?);
    let reported = match &details {
        Some(details) => format!("{summary}\n{details}"),
        None => summary,
    };
    if !adapter.note_warning(WarningKind::Config, &reported) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    thread_less(adapter, notice)
}

pub(super) fn deprecation_notice(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Some(summary) = human(params, "summary") else {
        record_unprojected("deprecationNotice");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let mut message = format!("Codex deprecation notice: {summary}");
    if let Some(details) = human(params, "details") {
        let _ = write!(message, "\n{details}");
    }
    thread_less(
        adapter,
        diagnostic(notice(
            SessionNoticeLevel::Info,
            "codex deprecation",
            message,
        )?),
    )
}

pub(super) fn model_rerouted(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Some(session) = informational_session(adapter, params)? else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    let (Ok(from), Ok(to)) = (
        text(params, "fromModel", MODEL_BYTES),
        text(params, "toModel", MODEL_BYTES),
    ) else {
        record_unprojected("model/rerouted");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let Ok(model_id) = RequiredText::new("modelId", to) else {
        record_unprojected("model/rerouted");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let reason = match text(params, "reason", usize::MAX).ok() {
        Some("highRiskCyberActivity") => {
            "because it flagged possible high-risk cybersecurity activity"
        }
        _ => "for a safety reason",
    };
    let notice = notice(
        SessionNoticeLevel::Warning,
        "codex model",
        format!(
            "Codex answered with {} instead of the requested {} {reason}.",
            clean(to, MODEL_BYTES),
            clean(from, MODEL_BYTES)
        ),
    )?;
    Ok(IngressDisposition::Events(vec![
        IncomingEvent::Session {
            id: session.clone(),
            event: SessionScopedEvent::TurnModel { model_id },
        },
        IncomingEvent::Session {
            id: session,
            event: notice,
        },
    ]))
}

pub(super) fn model_verification(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Some(session) = informational_session(adapter, params)? else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    let Some(verifications) = params.get("verifications").and_then(Value::as_array) else {
        record_unprojected("model/verification");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let trusted_access = verifications
        .iter()
        .any(|verification| verification.as_str() == Some("trustedAccessForCyber"));
    if !trusted_access {
        return Ok(IngressDisposition::IgnoredLate);
    }
    single(
        session,
        notice(
            SessionNoticeLevel::Warning,
            "codex model",
            "Codex flagged this chat for possible cybersecurity risk, so responses may be \
             slower while extra safety checks run. Verifying the account for Trusted Access \
             for Cyber authorizes security work."
                .to_owned(),
        )?,
    )
}

pub(super) fn model_safety_buffering(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    if informational_session(adapter, params)?.is_none() {
        record_unprojected("model/safetyBuffering/updated");
    }
    Ok(IngressDisposition::IgnoredLate)
}

pub(super) fn auth_recovery(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
    started: bool,
) -> Result<IngressDisposition, IngressError> {
    let Some(session) = informational_session(adapter, params)? else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    let Ok(provider) = text(params, "provider", MODEL_BYTES) else {
        return Ok(IngressDisposition::IgnoredLate);
    };
    let lead = if started {
        "is renewing"
    } else {
        "finished renewing"
    };
    let mut message = format!(
        "Codex {lead} its sign-in to {}",
        clean(provider, MODEL_BYTES)
    );
    match human(params, "message") {
        Some(detail) => _ = write!(message, ": {detail}"),
        None => message.push('.'),
    }
    single(
        session,
        diagnostic(notice(SessionNoticeLevel::Info, "codex sign-in", message)?),
    )
}

pub(super) fn world_writable_warning(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let (Some(samples), Some(extra), Some(failed_scan)) = (
        params.get("samplePaths").and_then(Value::as_array),
        params.get("extraCount").and_then(Value::as_u64),
        params.get("failedScan").and_then(Value::as_bool),
    ) else {
        record_unprojected("windows/worldWritableWarning");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let mut message = String::from(
        "Codex's Windows sandbox cannot protect folders that other users can write to.",
    );
    if !samples.is_empty() || extra > 0 {
        let total = extra.saturating_add(samples.len() as u64);
        let _ = write!(message, " It found {total}");
        let mut separator = ", including ";
        for path in samples
            .iter()
            .take(SAMPLE_FOLDERS)
            .filter_map(Value::as_str)
        {
            if let Some(name) = file_name(path) {
                let _ = write!(message, "{separator}{name}");
                separator = ", ";
            }
        }
        message.push('.');
    }
    if failed_scan {
        message.push_str("\nCodex could not finish checking for them.");
    }
    thread_less(
        adapter,
        notice(SessionNoticeLevel::Warning, "codex sandbox", message)?,
    )
}

fn thread_less(
    adapter: &mut CodexAdapter,
    notice: SessionScopedEvent,
) -> Result<IngressDisposition, IngressError> {
    match adapter.bound_thread_id() {
        Some(bound) => single(adapter.thread_session_id(bound).map_err(identity)?, notice),
        None => {
            adapter.buffer_session_notice(notice);
            Ok(IngressDisposition::IgnoredLate)
        }
    }
}

fn turn_session(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<Option<ScopedExternalId>, IngressError> {
    let thread = text(params, "threadId", ID_BYTES)?;
    if adapter.bound_thread_id().is_none() {
        return Ok(None);
    }
    let session = adapter.thread_session_id(thread).map_err(identity)?;
    let turn = text(params, "turnId", ID_BYTES)?;
    if adapter.expect_turn(turn).is_ok() {
        Ok(Some(session))
    } else if adapter.has_active_turn() {
        Err(IngressError::Identity)
    } else {
        Ok(None)
    }
}

pub(super) fn informational_session(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<Option<ScopedExternalId>, IngressError> {
    match turn_session(adapter, params) {
        Err(IngressError::Malformed) => Ok(None),
        session => session,
    }
}

pub(super) fn single(
    session: ScopedExternalId,
    event: SessionScopedEvent,
) -> Result<IngressDisposition, IngressError> {
    Ok(IncomingEvent::Session { id: session, event }.into())
}

pub(super) fn notice(
    level: SessionNoticeLevel,
    source: &'static str,
    message: String,
) -> Result<SessionScopedEvent, IngressError> {
    let message = clip(&message, SESSION_NOTICE_TEXT_BYTES);
    Ok(SessionScopedEvent::Notice(SessionNotice {
        usage_limit: None,
        identity: None,
        diagnostic: false,
        level,
        text: RequiredText::new("noticeText", message).map_err(|_| IngressError::Content)?,
        source: Some(RequiredText::new("noticeSource", source).map_err(|_| IngressError::Content)?),
    }))
}

fn diagnostic(mut event: SessionScopedEvent) -> SessionScopedEvent {
    if let SessionScopedEvent::Notice(notice) = &mut event {
        notice.diagnostic = true;
    }
    event
}

pub(super) fn human(params: &Map<String, Value>, key: &str) -> Option<String> {
    let value = params.get(key)?.as_str()?;
    let value = sanitize(&neutralized(value, true));
    let value = clip(value.trim(), PART_BYTES);
    (!value.is_empty()).then_some(value)
}

fn clean(value: &str, max: usize) -> String {
    clip(neutralized(value, true).trim(), max)
}

fn file_name(path: &str) -> Option<String> {
    let name = clean(path.rsplit(['/', '\\']).next()?, FILE_NAME_BYTES);
    (!name.is_empty()).then_some(name)
}

fn start_line(params: &Map<String, Value>) -> Option<u64> {
    params
        .get("range")?
        .get("start")?
        .get("line")?
        .as_u64()
        .filter(|line| *line >= 1)
}

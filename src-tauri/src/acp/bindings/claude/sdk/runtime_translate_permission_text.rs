//! Text, label, summary, and reason formatting for Claude Code permission and
//! elicitation approval cards.

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{AlwaysAllowScope, AlwaysAllowScopes, ToolCategory},
    permissions::PermissionDecision,
};
use sage_core::limits::LIMITS;
use std::collections::BTreeMap;

use super::super::{
    bridge::{PermissionAsk, PermissionChoice, notices_clip},
    tools::ToolSpec,
};
use crate::acp::bindings::{
    adapter::{AdapterRuntimeError, ResourceMapper},
    command_summary::{CommandSummaryError, sanitize_command_summary},
};
use crate::acp::redaction::text::{neutralized, redact_reply};

const COMMAND_TOO_LONG: &str = "command too long to display";
const COMMAND_UNDISPLAYABLE: &str = "command cannot be displayed safely";
const COMMAND_HIDDEN: &str =
    "command hidden: contains content Sage will not display; review before approving";
const SWITCH_TEXT_CHARS: usize = 16_384;
const PERMISSION_PAYLOAD_BYTES: usize = 65_536;

pub(super) fn displayable_command(command: &str) -> SafeText<65536> {
    let text = match sanitize_command_summary(command) {
        Ok(shown) if shown.as_str().len() <= PERMISSION_PAYLOAD_BYTES => return shown,
        Ok(_) | Err(CommandSummaryError::TooLong) => COMMAND_TOO_LONG,
        Err(CommandSummaryError::Undisplayable) => COMMAND_UNDISPLAYABLE,
        Err(CommandSummaryError::Hidden) => COMMAND_HIDDEN,
    };
    SafeText::new("permissionCommand", text).expect("static command placeholder")
}

pub(super) fn build_summary(
    label: &str,
    category: ToolCategory,
    spec: &ToolSpec,
    command_input: Option<&SafeText<65536>>,
) -> Result<SafeText<65536>, AdapterRuntimeError> {
    if let Some(cmd) = command_input
        && category == ToolCategory::Execute
    {
        return Ok(cmd.clone());
    }
    let shown = match category {
        ToolCategory::SwitchMode => with_plan_text(label, spec.plan_text.as_deref()),
        ToolCategory::Edit | ToolCategory::Delete => {
            pending_file_action(label).unwrap_or_else(|| label.to_owned())
        }
        _ => label.to_owned(),
    };
    SafeText::new("permissionSummary", shown)
        .or_else(|_| SafeText::new("permissionSummary", label))
        .map_err(|_| AdapterRuntimeError::Frame)
}

pub(super) fn build_reason(
    ask: &PermissionAsk,
    spec: &ToolSpec,
    label: &str,
    summary: &str,
    resources: &dyn ResourceMapper,
) -> Option<SafeText<2048>> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(decision) = &ask.decision_reason
        && let Some(clean) = clean_reason_text(decision, 1024)
    {
        parts.push(clean);
    }
    if let Some(blocked) = &ask.blocked_path {
        let shown_path = match resources.map_existing(blocked) {
            Ok(mapped) => mapped.relative_path.as_str().to_owned(),
            Err(_) => clean_reason_text(blocked, 512).unwrap_or_else(|| "[redacted]".to_owned()),
        };
        if !parts.iter().any(|p| p.contains(&shown_path)) {
            parts.push(format!("Blocked path: {shown_path}"));
        }
    }
    if let Some(desc) = &ask.description
        && !is_redundant_description(desc, spec, label, summary, &parts)
        && let Some(clean) = clean_reason_text(desc, 1024)
    {
        parts.push(clean);
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(" — ");
    let clipped = notices_clip(&joined, 2048);
    SafeText::new("permissionReason", clipped).ok()
}

fn is_redundant_description(
    desc: &str,
    spec: &ToolSpec,
    label: &str,
    summary: &str,
    existing_parts: &[String],
) -> bool {
    let trimmed = desc.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("redacted") {
        return true;
    }
    if trimmed == label || trimmed == summary || trimmed == summary.trim_end_matches('?') {
        return true;
    }
    if existing_parts.iter().any(|part| part.contains(trimmed)) {
        return true;
    }
    spec.paths.iter().any(|path| {
        let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
        trimmed == base || trimmed == path
    })
}

fn clean_reason_text(raw: &str, max: usize) -> Option<String> {
    let neutral = neutralized(raw, true);
    let redacted = redact_reply("permissionReason", neutral.trim(), max.saturating_mul(2)).ok()?;
    let trimmed = redacted.trim();
    (!trimmed.is_empty()).then(|| notices_clip(trimmed, max))
}

fn with_plan_text(label: &str, plan: Option<&str>) -> String {
    let text = plan.map(str::trim).unwrap_or("");
    let mut limit = SWITCH_TEXT_CHARS;
    while limit > 0 && !text.is_empty() {
        let mut shown = format!("{label}\n\n");
        shown.extend(text.chars().take(limit));
        if text.chars().nth(limit).is_some() {
            shown.push('…');
        }
        if shown.len() <= PERMISSION_PAYLOAD_BYTES {
            return shown;
        }
        limit /= 2;
    }
    label.to_owned()
}

fn pending_file_action(label: &str) -> Option<String> {
    [
        ("Edited ", "Edit "),
        ("Created ", "Create "),
        ("Deleted ", "Delete "),
    ]
    .into_iter()
    .find_map(|(done, ask)| label.strip_prefix(done).map(|path| format!("{ask}{path}?")))
}

pub(super) fn always_allow_scopes_of(always: &[&PermissionChoice]) -> AlwaysAllowScopes {
    let scopes: Option<Vec<_>> = always
        .iter()
        .map(|opt| {
            Some(AlwaysAllowScope {
                id: SafeText::new("alwaysScopeId", opt.id.as_str()).ok()?,
                label: SafeText::new("alwaysScopeLabel", opt.label.trim())
                    .ok()
                    .filter(|label| !label.as_str().is_empty())?,
            })
        })
        .collect();
    scopes
        .and_then(|scopes| BoundedVec::new("alwaysAllowScopes", scopes).ok())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::acp::bindings::claude::sdk) enum DenialState {
    Pending,
    Committed,
    Queued,
    Written,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::acp::bindings::claude::sdk) enum PermissionReply {
    AllowOnce,
    AllowAlways,
    Deny,
    Cancelled,
}

#[derive(Debug, Clone)]
pub(in crate::acp::bindings::claude::sdk) struct DenialRecord {
    pub(in crate::acp::bindings::claude::sdk) wire_id: String,
    pub(in crate::acp::bindings::claude::sdk) tool_id: String,
    pub(in crate::acp::bindings::claude::sdk) reply: PermissionReply,
    pub(in crate::acp::bindings::claude::sdk) state: DenialState,
    pub(in crate::acp::bindings::claude::sdk) sequence: u64,
    pub(in crate::acp::bindings::claude::sdk) allow_once_option_id: Option<String>,
    pub(in crate::acp::bindings::claude::sdk) allow_always_option_ids: Vec<String>,
}

pub(super) fn reserve_denial(
    denials: &mut BTreeMap<String, DenialRecord>,
    next_sequence: &mut u64,
    wire_id: &str,
    tool_id: String,
    allow_once_option_id: Option<String>,
    allow_always_option_ids: Vec<String>,
) {
    let limit = LIMITS.queues.server_requests_per_session as usize;
    if denials.len() >= limit {
        let oldest = denials
            .iter()
            .filter(|(_, record)| record.state != DenialState::Pending)
            .min_by_key(|(_, record)| record.sequence)
            .map(|(id, _)| id.clone());
        if let Some(oldest) = oldest {
            denials.remove(&oldest);
        }
    }
    *next_sequence += 1;
    denials.insert(
        wire_id.to_owned(),
        DenialRecord {
            wire_id: wire_id.to_owned(),
            tool_id,
            reply: PermissionReply::Deny,
            state: DenialState::Pending,
            sequence: *next_sequence,
            allow_once_option_id,
            allow_always_option_ids,
        },
    );
}

pub(in crate::acp::bindings::claude::sdk) fn select_allow_always_id(
    record: &DenialRecord,
    decision: &PermissionDecision,
) -> Option<String> {
    let PermissionDecision::AllowAlways(scope) = decision else {
        return None;
    };
    match scope {
        None => record.allow_always_option_ids.first().cloned(),
        Some(scope) => record
            .allow_always_option_ids
            .iter()
            .find(|id| id.as_str() == scope.as_str())
            .cloned(),
    }
}

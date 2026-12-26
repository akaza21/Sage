use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{AlwaysAllowScope, AlwaysAllowScopes, ToolCategory},
};
use sage_core::limits::LIMITS;

use super::super::{
    bridge::{AlwaysChoice, PermissionAsk, notices_clip},
    tools::ToolSpec,
};
use super::{SdkTranslator, diffs::pending_file_change};
use sage_acp_core::{
    AdapterRuntimeError, CommandSummaryError, OrAdapterError, ResourceMapper,
    sanitize_permission_command_with_cwd,
};
use sage_acp_core::{neutralized, pending_file_action, redact_reply, text_under_label};

const PERMISSION_PAYLOAD_BYTES: usize = 65_536;

pub(super) fn displayable_command(
    command: &str,
    cwd: Option<&str>,
    resources: &dyn ResourceMapper,
) -> SafeText<65536> {
    let roots = resources.lexical_roots();
    let text = match sanitize_permission_command_with_cwd(command, cwd, &roots) {
        Ok(shown) if shown.as_str().len() <= PERMISSION_PAYLOAD_BYTES => return shown,
        Ok(_) => CommandSummaryError::TooLong,
        Err(error) => error,
    };
    SafeText::new("permissionCommand", text.placeholder()).expect("static command placeholder")
}

pub(super) fn build_summary(
    label: &str,
    category: ToolCategory,
    spec: &ToolSpec,
    command_input: Option<&SafeText<65536>>,
    resources: &dyn ResourceMapper,
) -> Result<SafeText<65536>, AdapterRuntimeError> {
    if let Some(cmd) = command_input
        && category == ToolCategory::Execute
    {
        return Ok(cmd.clone());
    }
    let shown = match category {
        ToolCategory::SwitchMode => with_plan_text(label, spec.plan_text.as_deref()),
        ToolCategory::Edit | ToolCategory::Create | ToolCategory::Delete => {
            pending_file_change(spec, resources)
                .or_else(|| pending_file_action(label))
                .unwrap_or_else(|| label.to_owned())
        }
        ToolCategory::Mcp => {
            let values = command_input.map(|values| format!("\n{}", values.as_str()));
            let server = spec.mcp_server.as_deref().map(|name| format!(" · {name}"));
            [Some(label.to_owned()), server, values]
                .into_iter()
                .flatten()
                .collect()
        }
        _ => label.to_owned(),
    };
    SafeText::new("permissionSummary", shown)
        .or_else(|_| SafeText::new("permissionSummary", label))
        .or_frame()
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
    SafeText::new("permissionReason", notices_clip(&parts.join(" — "), 2048)).ok()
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
    let asked = summary.lines().next().unwrap_or_default();
    if [label, summary, asked, asked.trim_end_matches('?')].contains(&trimmed) {
        return true;
    }
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = trimmed.trim_end_matches(['…', '.']);
    if (spec.command.as_deref()).is_some_and(|command| words(command).starts_with(&words(cut))) {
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
    let raw = plan.unwrap_or_default().trim();
    let cleaned = redact_reply("planMarkdown", raw, PERMISSION_PAYLOAD_BYTES).unwrap_or_default();
    text_under_label(label, cleaned.trim(), |shown| {
        shown.len() <= PERMISSION_PAYLOAD_BYTES
    })
}

pub(super) fn always_allow_scopes_of(always: &[AlwaysChoice]) -> AlwaysAllowScopes {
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
pub(in crate::sdk) enum DenialState {
    Pending,
    Committed,
    Queued,
    Written,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::sdk) enum PermissionReply {
    AllowOnce,
    AllowAlways,
    Deny,
    Cancelled,
}

#[derive(Debug, Clone)]
pub(in crate::sdk) struct DenialRecord {
    pub(in crate::sdk) tool_id: String,
    pub(in crate::sdk) reply: PermissionReply,
    pub(in crate::sdk) state: DenialState,
    pub(in crate::sdk) sequence: u64,
    pub(in crate::sdk) once: &'static str,
    pub(in crate::sdk) always: Vec<String>,
}

impl DenialRecord {
    pub(in crate::sdk) fn always_id(&self, scope: Option<&str>) -> Option<&String> {
        self.always
            .iter()
            .find(|id| scope.is_none_or(|scope| scope == id.as_str()))
    }
}

impl SdkTranslator {
    pub(super) fn reserve_denial(
        &mut self,
        wire_id: String,
        tool_id: String,
        once: &'static str,
        always: Vec<String>,
    ) {
        if self.denials.len() >= LIMITS.queues.server_requests_per_session as usize {
            let settled = self
                .denials
                .iter()
                .filter(|(_, record)| record.state != DenialState::Pending);
            let oldest = settled.min_by_key(|(_, record)| record.sequence);
            if let Some(oldest) = oldest.map(|(id, _)| id.clone()) {
                self.denials.remove(&oldest);
            }
        }
        self.denials_reserved += 1;
        let record = DenialRecord {
            tool_id,
            reply: PermissionReply::Deny,
            state: DenialState::Pending,
            sequence: self.denials_reserved,
            once,
            always,
        };
        self.denials.insert(wire_id, record);
    }
}

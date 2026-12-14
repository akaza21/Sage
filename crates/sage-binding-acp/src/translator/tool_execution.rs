use serde_json::{Map, Value};

use super::tool_classify::is_side_effect_other_tool_name;
use super::tool_input::{command_cwd, command_exit_code};
use super::tool_mcp::{McpToolInfo, tool_name_candidates};
use super::{ResourceMapper, StandardAcpTranslator, TranslationError};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{SafeResourceLocation, ToolCategory, ToolDetail, ToolExecution},
};
use sage_core::limits::LIMITS;

const OUTPUT_TAIL_BYTES: usize = 16_384;
const MAX_PENDING_WRITE_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, Default)]
pub(super) struct CommandOutcome {
    cwd: Option<SafeResourceLocation>,
    exit_code: Option<i32>,
    tail: Option<SafeText<16384>>,
    truncated: bool,
    side_effect: bool,
    mcp_server: Option<SafeText<128>>,
    mcp_tool: Option<SafeText<128>>,
    detail: Option<ToolDetail>,
    pending_write: Option<(String, String)>,
    pending_write_rejected: bool,
}

fn write_pair_bytes(path: &str, content: &str) -> usize {
    path.len().saturating_add(content.len())
}

impl CommandOutcome {
    pub(super) fn tail_bytes(&self) -> usize {
        self.tail.as_ref().map_or(0, |text| text.as_str().len())
    }

    pub(super) fn pending_write_bytes(&self) -> usize {
        self.pending_write
            .as_ref()
            .map_or(0, |(path, content)| write_pair_bytes(path, content))
    }
}

impl StandardAcpTranslator {
    pub(crate) fn parse_mcp_tool_name(raw: &str) -> Option<(&str, &str)> {
        if let Some(rest) = raw.strip_prefix("mcp__") {
            let (server, tool) = rest.split_once("__")?;
            return (!server.is_empty() && !tool.is_empty()).then_some((server, tool));
        }
        if let Some(rest) = raw.strip_prefix("mcp_") {
            let (server, tool) = rest.split_once('_')?;
            return (!server.is_empty() && !tool.is_empty()).then_some((server, tool));
        }
        None
    }

    pub(crate) fn tracked_mcp_tool(&self, id: &str) -> Option<(&str, &str)> {
        if self.tool_categories.get(id) != Some(&ToolCategory::Mcp) {
            return None;
        }
        let outcome = self.command_outcomes.get(id)?;
        Some((
            outcome.mcp_server.as_ref()?.as_str(),
            outcome.mcp_tool.as_ref()?.as_str(),
        ))
    }

    pub(crate) fn is_tool_terminal(&self, id: &str) -> bool {
        self.tools.get(id).is_some_and(|state| state.is_terminal())
    }

    pub(super) fn reports_new_exit_code(
        &self,
        id: &str,
        category: ToolCategory,
        update: &Map<String, Value>,
    ) -> bool {
        category == ToolCategory::Execute
            && command_exit_code(update).is_some_and(|code| {
                self.command_outcomes
                    .get(id)
                    .and_then(|outcome| outcome.exit_code)
                    != Some(code)
            })
    }

    pub(super) fn record_command_outcome(
        &mut self,
        id: &str,
        category: ToolCategory,
        update: &Map<String, Value>,
        terminal_output: Option<&str>,
        resources: &impl ResourceMapper,
        mcp: Option<&McpToolInfo>,
    ) -> Result<(), TranslationError> {
        let cwd = (category == ToolCategory::Execute)
            .then(|| command_cwd(update, resources))
            .flatten();
        let exit_code = (category == ToolCategory::Execute)
            .then(|| command_exit_code(update))
            .flatten();
        let mcp_server = (category == ToolCategory::Mcp)
            .then(|| mcp.map(|info| info.server.clone()))
            .flatten();
        let effective_server = mcp_server.as_ref().map(SafeText::as_str).or_else(|| {
            self.command_outcomes
                .get(id)
                .and_then(|outcome| outcome.mcp_server.as_ref())
                .map(SafeText::as_str)
        });
        let mcp_tool = (category == ToolCategory::Mcp)
            .then(|| effective_server.and_then(|server| canonical_mcp_tool_name(update, server)))
            .flatten()
            .and_then(|name| SafeText::<128>::new("mcpTool", name).ok());
        let side_effect = is_side_effect_other_tool(update);
        let tail = terminal_output
            .filter(|output| !output.is_empty())
            .map(output_tail)
            .transpose()?;
        if cwd.is_none()
            && exit_code.is_none()
            && tail.is_none()
            && !side_effect
            && mcp_server.is_none()
            && mcp_tool.is_none()
        {
            return Ok(());
        }
        let mut outcome = self.command_outcomes.get(id).cloned().unwrap_or_default();
        if cwd.is_some() {
            outcome.cwd = cwd;
        }
        if exit_code.is_some() {
            outcome.exit_code = exit_code;
        }
        if side_effect {
            outcome.side_effect = true;
        }
        if mcp_server.is_some() {
            outcome.mcp_server = mcp_server;
        }
        if mcp_tool.is_some() {
            outcome.mcp_tool = mcp_tool;
        }
        if let Some((tail, truncated)) = tail {
            let previous = outcome.tail.as_ref().map_or(0, |tail| tail.as_str().len());
            let total = self
                .command_tail_bytes
                .saturating_sub(previous)
                .saturating_add(tail.as_str().len());
            if total <= LIMITS.wire.item_bytes_per_turn as usize {
                self.command_tail_bytes = total;
                outcome.tail = Some(tail);
                outcome.truncated = truncated;
            }
        }
        self.command_outcomes.insert(id.to_owned(), outcome);
        Ok(())
    }

    pub(super) fn has_pending_write(&self, id: &str) -> bool {
        self.command_outcomes.get(id).is_some_and(|outcome| {
            outcome.pending_write.is_some() || outcome.pending_write_rejected
        })
    }

    pub(super) fn record_pending_write(&mut self, id: &str, write: Option<(String, String)>) {
        let Some((path, content)) = write else {
            return;
        };
        let bytes = write_pair_bytes(&path, &content);
        let old = self
            .command_outcomes
            .get(id)
            .map_or(0, CommandOutcome::pending_write_bytes);
        let next_total = self
            .pending_write_bytes
            .saturating_sub(old)
            .saturating_add(bytes);
        if next_total > MAX_PENDING_WRITE_BYTES {
            self.command_outcomes
                .entry(id.to_owned())
                .or_default()
                .pending_write_rejected = true;
            return;
        }
        self.pending_write_bytes = next_total;
        let entry = self.command_outcomes.entry(id.to_owned()).or_default();
        entry.pending_write = Some((path, content));
        entry.pending_write_rejected = false;
    }

    pub(super) fn take_pending_write(&mut self, id: &str) -> Option<(String, String)> {
        let taken = self
            .command_outcomes
            .get_mut(id)
            .and_then(|outcome| outcome.pending_write.take())?;
        let bytes = write_pair_bytes(&taken.0, &taken.1);
        self.pending_write_bytes = self.pending_write_bytes.saturating_sub(bytes);
        Some(taken)
    }

    pub(super) fn record_tool_detail(&mut self, id: &str, detail: Option<ToolDetail>) {
        if let Some(detail) = detail {
            self.command_outcomes
                .entry(id.to_owned())
                .or_default()
                .detail = Some(detail);
        }
    }

    pub(super) fn tool_detail(&self, id: &str) -> Option<&ToolDetail> {
        self.command_outcomes
            .get(id)
            .and_then(|outcome| outcome.detail.as_ref())
    }

    pub(super) fn tool_execution(
        &self,
        id: &str,
        category: ToolCategory,
    ) -> Result<ToolExecution, TranslationError> {
        let outcome = self.command_outcomes.get(id);
        Ok(ToolExecution {
            cwd: outcome.and_then(|outcome| outcome.cwd.clone()),
            task_lifecycle: (category == ToolCategory::Subagent
                && self.profile.task_tool_lifecycle)
                .then_some(true),
            exit_code: outcome.and_then(|outcome| outcome.exit_code),
            output_tail: outcome.and_then(|outcome| outcome.tail.clone()),
            output_truncated: outcome.is_some_and(|outcome| outcome.truncated),
            mcp_server: outcome
                .and_then(|outcome| outcome.mcp_server.clone())
                .map(Box::new),
            side_effect: outcome.is_some_and(|outcome| outcome.side_effect),
            detail: outcome
                .and_then(|outcome| outcome.detail.clone())
                .map(Box::new),
            ..Default::default()
        })
    }
}

fn is_side_effect_other_tool(update: &Map<String, Value>) -> bool {
    tool_name_candidates(update).any(is_side_effect_other_tool_name)
        || update
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(is_side_effect_other_tool_name)
}

fn canonical_mcp_tool_name<'a>(
    update: &'a Map<String, Value>,
    expected_server: &str,
) -> Option<&'a str> {
    let explicit_mcp = update.get("kind").and_then(Value::as_str) == Some("mcp");
    let meta = update.get("_meta").and_then(Value::as_object);
    for candidate in [
        update.get("name"),
        meta.and_then(|m| m.get("toolName")),
        meta.and_then(|m| m.get("claudeCode"))
            .and_then(|v| v.get("toolName")),
        meta.and_then(|m| m.get("opencode"))
            .and_then(|v| v.get("toolName")),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    {
        if let Some((server, tool)) = StandardAcpTranslator::parse_mcp_tool_name(candidate) {
            if server == expected_server {
                return Some(tool);
            }
        } else if explicit_mcp {
            let trimmed = candidate.trim();
            if !trimmed.is_empty() && !trimmed.starts_with("mcp_") {
                return Some(trimmed);
            }
        }
    }
    if !explicit_mcp {
        return None;
    }
    let title = update.get("title").and_then(Value::as_str)?.trim();
    let body = title
        .strip_prefix("Run ")
        .or_else(|| title.strip_prefix("run "))
        .unwrap_or(title)
        .trim();
    if let Some((server, tool)) = StandardAcpTranslator::parse_mcp_tool_name(body) {
        return (server == expected_server).then_some(tool);
    }
    (!body.is_empty() && !body.contains(char::is_whitespace) && !body.starts_with("mcp_"))
        .then_some(body)
}

fn output_tail(output: &str) -> Result<(SafeText<16384>, bool), TranslationError> {
    let mut start = output.len().saturating_sub(OUTPUT_TAIL_BYTES);
    while !output.is_char_boundary(start) {
        start = start.saturating_add(1);
    }
    Ok((
        SafeText::new("toolOutputTail", &output[start..])?,
        start != 0,
    ))
}

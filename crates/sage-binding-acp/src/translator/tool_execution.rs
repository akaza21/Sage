use sage_acp_core::MessageFields;
use sage_acp_protocol::{
    contract::SafeText,
    intent::{NormalizedPayload, SafeResourceLocation, ToolCategory, ToolDetail, ToolExecution},
    lifecycle::ToolState,
};
use sage_core::limits::LIMITS;

use super::decode::{Locations, lifecycle_for_tool};
use super::events::item_key;
use super::tool_classify::is_side_effect_other_tool_name;
use super::tool_input::{command_cwd, command_exit_code};
use super::tool_mcp::{McpToolInfo, bare_tool_title, parse_mcp_tool_name, tool_name_candidates};
use super::tool_snapshots::CommandSnapshot;
use super::{AdapterEvent, Fields, ResourceMapper, StandardAcpTranslator, TranslationError};

const OUTPUT_TAIL_BYTES: usize = 16_384;
const MAX_PENDING_WRITE_BYTES: usize = 1_048_576;

#[derive(Debug, Default)]
pub(super) struct ToolRecord {
    pub(super) category: Option<ToolCategory>,
    pub(super) label: Option<SafeText<512>>,
    pub(super) input: Option<SafeText<65536>>,
    pub(super) settled_report: Option<ToolState>,
    pub(super) snapshot: CommandSnapshot,
    pub(super) detail: Option<ToolDetail>,
    cwd: Option<SafeResourceLocation>,
    exit_code: Option<i32>,
    tail: Option<SafeText<16384>>,
    truncated: bool,
    side_effect: bool,
    mcp_server: Option<SafeText<128>>,
    mcp_tool: Option<SafeText<128>>,
    pending_write: Option<(String, String)>,
    pending_write_rejected: bool,
}

impl StandardAcpTranslator {
    pub(super) fn record(&self, id: &str) -> Option<&ToolRecord> {
        self.turn.records.get(id)
    }

    pub(super) fn record_mut(&mut self, id: &str) -> &mut ToolRecord {
        self.turn.records.entry(id.to_owned()).or_default()
    }

    pub(super) fn bytes_of_others(&self, id: &str, bytes: impl Fn(&ToolRecord) -> usize) -> usize {
        let others = self.turn.records.iter().filter(|(other, _)| *other != id);
        others.map(|(_, record)| bytes(record)).sum()
    }

    pub(crate) fn tracked_mcp_tool(&self, id: &str) -> Option<(&str, &str)> {
        let record = self
            .record(id)
            .filter(|record| record.category == Some(ToolCategory::Mcp))?;
        Some((
            record.mcp_server.as_ref()?.as_str(),
            record.mcp_tool.as_ref()?.as_str(),
        ))
    }

    pub(crate) fn is_tool_terminal(&self, id: &str) -> bool {
        self.tools.get(id).is_some_and(|state| state.is_terminal())
    }

    pub(super) fn reports_new_exit_code(
        &self,
        id: &str,
        category: ToolCategory,
        update: &Fields,
    ) -> bool {
        category == ToolCategory::Execute
            && command_exit_code(update).is_some_and(|code| {
                self.record(id).and_then(|record| record.exit_code) != Some(code)
            })
    }

    pub(super) fn record_command_outcome(
        &mut self,
        id: &str,
        category: ToolCategory,
        update: &Fields,
        terminal_output: Option<&str>,
        resources: &impl ResourceMapper,
        mcp: Option<&McpToolInfo>,
    ) -> Result<(), TranslationError> {
        let tail = match terminal_output.filter(|output| !output.is_empty()) {
            Some(output) => {
                let (tail, truncated) = output_tail(output)?;
                let others = self.bytes_of_others(id, |record| text_bytes(record.tail.as_ref()));
                let fits = others + tail.as_str().len() <= LIMITS.wire.item_bytes_per_turn as usize;
                fits.then_some((tail, truncated))
            }
            None => None,
        };
        let record = self.record_mut(id);
        record.side_effect |= is_side_effect_other_tool(update);
        match category {
            ToolCategory::Execute => {
                record.cwd = command_cwd(update, resources).or(record.cwd.take());
                record.exit_code = command_exit_code(update).or(record.exit_code);
            }
            ToolCategory::Mcp => {
                let server = mcp.map(|info| info.server.clone());
                record.mcp_server = server.or(record.mcp_server.take());
                let named = record
                    .mcp_server
                    .as_ref()
                    .and_then(|server| canonical_mcp_tool_name(update, server.as_str()))
                    .and_then(|name| SafeText::new("mcpTool", name).ok());
                record.mcp_tool = named.or(record.mcp_tool.take());
            }
            _ => {}
        }
        if let Some((tail, truncated)) = tail {
            record.tail = Some(tail);
            record.truncated = truncated;
        }
        Ok(())
    }

    pub(super) fn record_pending_write(
        &mut self,
        id: &str,
        write: impl FnOnce() -> Option<(String, String)>,
    ) {
        let known = self
            .record(id)
            .is_some_and(|record| record.pending_write.is_some() || record.pending_write_rejected);
        let Some((path, content)) = (!known).then(write).flatten() else {
            return;
        };
        let waiting = self.bytes_of_others(id, |record| {
            let write = record.pending_write.as_ref();
            write.map_or(0, |(path, content)| path.len() + content.len())
        });
        let fits = waiting + path.len() + content.len() <= MAX_PENDING_WRITE_BYTES;
        let record = self.record_mut(id);
        record.pending_write = fits.then_some((path, content));
        record.pending_write_rejected = !fits;
    }

    pub(super) fn take_pending_write(&mut self, id: &str) -> Option<(String, String)> {
        self.turn.records.get_mut(id)?.pending_write.take()
    }

    pub(super) fn tool_card(
        &self,
        id: &str,
        category: ToolCategory,
        state: ToolState,
        label: SafeText<512>,
        output_summary: Option<SafeText<65536>>,
        locations: Locations,
    ) -> Result<AdapterEvent, TranslationError> {
        let record = self.record(id);
        let execution = record.map(|record| ToolExecution {
            cwd: record.cwd.clone(),
            exit_code: record.exit_code,
            output_tail: record.tail.clone(),
            output_truncated: record.truncated,
            mcp_server: record.mcp_server.clone().map(Box::new),
            side_effect: record.side_effect,
            detail: record.detail.clone().map(Box::new),
            ..Default::default()
        });
        let lifecycle = category == ToolCategory::Subagent && self.profile.task_tool_lifecycle;
        Ok(AdapterEvent::Item {
            external_key: item_key(id)?,
            lifecycle: lifecycle_for_tool(state),
            tool_state: Some(state),
            payload: NormalizedPayload::ToolCall {
                execution: ToolExecution {
                    task_lifecycle: lifecycle.then_some(true),
                    ..execution.unwrap_or_default()
                },
                category,
                label,
                input_summary: record.and_then(|record| record.input.clone()),
                output_summary,
                locations,
                command_activity: Default::default(),
            },
        })
    }
}

pub(super) fn text_bytes<const N: usize>(text: Option<&SafeText<N>>) -> usize {
    text.map_or(0, |text| text.as_str().len())
}

fn is_side_effect_other_tool(update: &Fields) -> bool {
    tool_name_candidates(update).any(is_side_effect_other_tool_name)
        || update
            .text("title")
            .is_some_and(is_side_effect_other_tool_name)
}

fn canonical_mcp_tool_name<'a>(update: &'a Fields, expected_server: &str) -> Option<&'a str> {
    let explicit_mcp = update.text("kind") == Some("mcp");
    for candidate in tool_name_candidates(update) {
        match parse_mcp_tool_name(candidate) {
            Some((server, tool)) if server == expected_server => return Some(tool),
            Some(_) => {}
            None => {
                let name = candidate.trim();
                if explicit_mcp && !name.is_empty() && !name.starts_with("mcp_") {
                    return Some(name);
                }
            }
        }
    }
    let title = bare_tool_title(update.text("title").filter(|_| explicit_mcp)?).trim();
    if let Some((server, tool)) = parse_mcp_tool_name(title) {
        return (server == expected_server).then_some(tool);
    }
    (!title.is_empty() && !title.contains(char::is_whitespace) && !title.starts_with("mcp_"))
        .then_some(title)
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

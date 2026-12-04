//! Live progress updates for running Claude Code tools (`tool_progress`).

use sage_acp_protocol::{
    contract::SafeText,
    intent::{TOOL_PROGRESS_BYTES, ToolCategory},
    lifecycle::ItemLifecycle,
};

use super::{SdkTranslator, TurnIds};
use crate::acp::bindings::{
    adapter::{AdapterEvent, AdapterRuntimeError},
    standard_acp::sanitize::{
        normalized_label_text, sanitized_command_output, sanitized_content_output,
    },
};

impl SdkTranslator {
    pub(in crate::acp::bindings::claude::sdk) fn can_enrich_tracked_tool(
        &self,
        id: &str,
        input: &serde_json::Value,
    ) -> bool {
        !input.is_null()
            && self.tools.get(id).is_some_and(|existing| {
                !existing.state.is_terminal()
                    && existing.locations.is_empty()
                    && existing.input_summary.is_none()
                    && !self.diffs.has_for_tool(id)
            })
    }

    pub(in crate::acp::bindings::claude::sdk) fn translate_tool_progress(
        &mut self,
        id: &str,
        output: Option<String>,
        progress: Option<String>,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(identity, out)?;
        let Some(tool) = self.tools.get_mut(id) else {
            return Ok(());
        };
        if tool.state.is_terminal() {
            return Ok(());
        }
        let mut changed = false;
        if let Some(raw) = output {
            let formatted = if tool.category == ToolCategory::Execute {
                sanitized_command_output(&raw).ok()
            } else {
                sanitized_content_output(&raw).ok()
            };
            if let Some(formatted) = formatted {
                let tail = if formatted.len() > 16384 {
                    let mut start = formatted.len() - 16384;
                    while !formatted.is_char_boundary(start) {
                        start += 1;
                    }
                    &formatted[start..]
                } else {
                    formatted.as_str()
                };
                if let Ok(safe) = SafeText::<16384>::new("toolOutputTail", tail) {
                    tool.execution.output_tail = Some(safe);
                    changed = true;
                }
            }
        }
        if let Some(raw) = progress
            && let Ok(safe) = normalized_label_text::<TOOL_PROGRESS_BYTES>("toolProgress", &raw)
        {
            tool.execution.progress = Some(Box::new(safe));
            changed = true;
        }
        if changed {
            self.push_tool_event(id, ItemLifecycle::Streaming, identity, out)?;
        }
        Ok(())
    }
}

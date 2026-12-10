use sage_acp_core::AdapterRuntimeError;
use sage_acp_protocol::intent::NormalizedPayload;
use sage_core::limits::LIMITS;

use super::super::PiRuntime;

impl PiRuntime {
    pub(super) fn cache_tool(
        &mut self,
        external_id: String,
        mut payload: NormalizedPayload,
        terminal: bool,
    ) -> Result<(), AdapterRuntimeError> {
        let turn = self
            .active_turn
            .as_mut()
            .ok_or(AdapterRuntimeError::Operation)?;
        let payload_bytes = |payload: &NormalizedPayload| {
            serde_json::to_vec(payload)
                .map(|bytes| bytes.len())
                .map_err(|_| AdapterRuntimeError::Frame)
        };
        let previous = turn
            .tools
            .get(&external_id)
            .map(payload_bytes)
            .transpose()?
            .unwrap_or(0);
        if terminal {
            turn.tools.remove(&external_id);
            turn.tool_snapshot_bytes = turn.tool_snapshot_bytes.saturating_sub(previous);
            return Ok(());
        }
        let budget = LIMITS.wire.item_bytes_per_turn as usize;
        let mut next = payload_bytes(&payload)?;
        let mut bytes = turn
            .tool_snapshot_bytes
            .saturating_sub(previous)
            .saturating_add(next);
        if bytes > budget {
            // Strip large cached `output_summary` payloads from active tools
            // while keeping every running tool entry present so subsequent
            // updates never fail with `Operation`.
            for (key, existing) in turn.tools.iter_mut() {
                if key == &external_id {
                    continue;
                }
                if let NormalizedPayload::ToolCall { output_summary, .. } = existing
                    && let Some(stripped) = output_summary.take()
                {
                    bytes = bytes.saturating_sub(stripped.as_str().len());
                    turn.tool_snapshot_bytes = turn
                        .tool_snapshot_bytes
                        .saturating_sub(stripped.as_str().len());
                }
            }
            if bytes > budget
                && let NormalizedPayload::ToolCall { output_summary, .. } = &mut payload
            {
                *output_summary = None;
                next = payload_bytes(&payload)?;
                bytes = turn
                    .tool_snapshot_bytes
                    .saturating_sub(previous)
                    .saturating_add(next);
            }
        }
        turn.tools.insert(external_id, payload);
        turn.tool_snapshot_bytes = bytes;
        Ok(())
    }
}

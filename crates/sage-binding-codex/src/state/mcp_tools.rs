use sage_acp_protocol::{
    contract::SafeText,
    intent::{NormalizedPayload, TOOL_PROGRESS_BYTES},
};

use super::CodexAdapter;

pub(crate) const RUNNING_MCP_TOOLS_MAX: usize = 32;

#[derive(Clone, Debug, PartialEq)]
struct RunningMcpTool {
    turn: String,
    item: String,
    payload: NormalizedPayload,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct RunningMcpTools {
    calls: Vec<RunningMcpTool>,
}

impl CodexAdapter {
    pub(crate) fn track_running_mcp_tool(
        &mut self,
        turn: &str,
        item: &str,
        payload: &NormalizedPayload,
    ) {
        let calls = &mut self.running_mcp_tools.calls;
        calls.retain(|call| call.item != item);
        if calls.len() == RUNNING_MCP_TOOLS_MAX {
            calls.remove(0);
        }
        calls.push(RunningMcpTool {
            turn: turn.to_owned(),
            item: item.to_owned(),
            payload: payload.clone(),
        });
    }

    pub(crate) fn forget_running_mcp_tool(&mut self, item: &str) {
        self.running_mcp_tools
            .calls
            .retain(|call| call.item != item);
    }

    pub(crate) fn clear_running_mcp_tools(&mut self) {
        self.running_mcp_tools.calls.clear();
    }

    #[cfg(any(test, feature = "test-support"))]
    #[cfg(test)]
    pub(crate) fn running_mcp_tool_count(&self) -> usize {
        self.running_mcp_tools.calls.len()
    }

    pub(crate) fn report_mcp_tool_progress(
        &mut self,
        turn: &str,
        item: &str,
        progress: Option<SafeText<TOOL_PROGRESS_BYTES>>,
    ) -> Option<NormalizedPayload> {
        let call = self
            .running_mcp_tools
            .calls
            .iter_mut()
            .find(|call| call.turn == turn && call.item == item)?;
        let NormalizedPayload::ToolCall { execution, .. } = &mut call.payload else {
            return None;
        };
        let progress = progress.map(Box::new);
        if execution.progress == progress {
            return None;
        }
        execution.progress = progress;
        Some(call.payload.clone())
    }
}

use sage_acp_protocol::{
    contract::SafeText,
    intent::{NormalizedPayload, TOOL_PROGRESS_BYTES},
};

use super::{CodexAdapter, push_bounded};

const RUNNING_MCP_TOOLS_MAX: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct RunningMcpTool {
    turn: String,
    item: String,
    payload: NormalizedPayload,
}

impl CodexAdapter {
    pub(crate) fn track_running_mcp_tool(
        &mut self,
        turn: &str,
        item: &str,
        payload: &NormalizedPayload,
    ) {
        self.forget_running_mcp_tool(item);
        let call = RunningMcpTool {
            turn: turn.to_owned(),
            item: item.to_owned(),
            payload: payload.clone(),
        };
        push_bounded(&mut self.running_mcp_tools, RUNNING_MCP_TOOLS_MAX, call);
    }

    pub(crate) fn forget_running_mcp_tool(&mut self, item: &str) {
        self.running_mcp_tools.retain(|call| call.item != item);
    }

    pub(crate) fn clear_running_mcp_tools(&mut self) {
        self.running_mcp_tools.clear();
    }

    pub(crate) fn report_mcp_tool_progress(
        &mut self,
        turn: &str,
        item: &str,
        progress: Option<SafeText<TOOL_PROGRESS_BYTES>>,
    ) -> Option<NormalizedPayload> {
        let call = (self.running_mcp_tools.iter_mut())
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

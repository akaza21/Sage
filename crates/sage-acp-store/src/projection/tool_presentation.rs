use serde::{Deserialize, Serialize};

use sage_acp_protocol::{
    contract::*,
    declared_test::CommandActivity,
    intent::{MAX_WEB_SOURCES, SafeResourceLocation, WebSource},
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubagentPresentationOrigin {
    #[default]
    Native,
    SageRun,
}

impl SubagentPresentationOrigin {
    fn is_native(&self) -> bool {
        matches!(self, Self::Native)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ToolPresentation {
    Read {
        label: SafeText<512>,
        resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_start: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_end: Option<u32>,
    },
    Edit {
        label: SafeText<512>,
        resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        additions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deletions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_hunk: Option<SafeText<8192>>,
    },
    Create {
        label: SafeText<512>,
        resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        additions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deletions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_hunk: Option<SafeText<8192>>,
    },
    Delete {
        label: SafeText<512>,
        resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        additions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deletions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_hunk: Option<SafeText<8192>>,
    },
    Move {
        label: SafeText<512>,
        resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
        #[serde(default, skip_serializing_if = "BoundedVec::is_empty")]
        original_resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        additions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deletions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_hunk: Option<SafeText<8192>>,
    },
    List {
        label: SafeText<512>,
        resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry_count: Option<u32>,
    },
    Search {
        label: SafeText<512>,
        query_summary: SafeText<16384>,
        resources: BoundedVec<SafeResourceLocation, 256>,
        match_count: Option<u32>,
        truncated: bool,
    },
    Execute {
        label: SafeText<512>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_command: Option<SafeText<2048>>,
        cwd: Option<SafeResourceLocation>,
        exit_code: Option<i32>,
        output_tail: Option<SafeText<16384>>,
        output_truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_head: Option<SafeText<{ sage_acp_protocol::intent::TOOL_OUTPUT_HEAD_BYTES }>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_total_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_omitted_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_omitted_lines: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_spill: Option<sage_acp_protocol::intent::SpillRef>,
        resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
        #[serde(default)]
        activity: CommandActivity,
    },
    Fetch {
        label: SafeText<512>,
        url: Option<SafeText<4096>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<SafeText<256>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_type: Option<SafeText<128>>,
    },
    WebSearch {
        label: SafeText<512>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<SafeText<512>>,
        #[serde(default, skip_serializing_if = "BoundedVec::is_empty")]
        sources: BoundedVec<WebSource, MAX_WEB_SOURCES>,
    },
    ImageView {
        label: SafeText<512>,
        resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
    },
    Think {
        label: SafeText<512>,
    },
    SwitchMode {
        label: SafeText<512>,
        mode_id: Option<SafeText<512>>,
        mode_label: Option<SafeText<512>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plan_markdown: Option<SafeText<65536>>,
    },
    Mcp {
        label: SafeText<512>,
        server_label: SafeText<512>,
        tool_label: SafeText<512>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_title: Option<SafeText<256>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        read_only: bool,
        /// Latest status line of a running call; absent once it is terminal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        progress: Option<SafeText<{ sage_acp_protocol::intent::TOOL_PROGRESS_BYTES }>>,
    },
    Subagent {
        label: SafeText<512>,
        activity_id: Option<SageActivityId>,
        #[serde(skip_serializing_if = "Option::is_none")]
        task_lifecycle: Option<bool>,
        #[serde(default, skip_serializing_if = "SubagentPresentationOrigin::is_native")]
        origin: SubagentPresentationOrigin,
    },
    Other {
        label: SafeText<512>,
        raw_kind: Option<SafeText<128>>,
    },
}

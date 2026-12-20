use crate::projection::{SubagentPresentationOrigin, ToolPresentation};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText, SageActivityId},
    declared_test::CommandActivity,
    intent::{NormalizedPayload, SafeResourceLocation, ToolCategory, ToolDetail, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;

use super::super::StoreError;

#[path = "agents_tool.rs"]
mod agents_tool;
use agents_tool::{extract_subthread_id, extract_subthread_title, is_agents_spawn_or_message};

fn contract(_: sage_acp_protocol::contract::ContractError) -> StoreError {
    StoreError::Corrupt("projection contract")
}

/// Drops a stored status line unless the call is still running. The store
/// terminalizes items (interrupt, crash, close) by lifecycle and tool state
/// alone, so the payload can still hold the last running line.
pub(super) fn retain_live_progress(
    payload: &mut NormalizedPayload,
    lifecycle: ItemLifecycle,
    tool_state: Option<ToolState>,
) {
    if let NormalizedPayload::ToolCall { execution, .. } = payload
        && (lifecycle.is_terminal() || tool_state != Some(ToolState::InProgress))
    {
        execution.progress = None;
    }
}

pub(super) struct ToolCallDecodeInput {
    pub category: ToolCategory,
    pub label: SafeText<512>,
    pub input_summary: Option<SafeText<65536>>,
    pub output_summary: Option<SafeText<65536>>,
    pub locations: BoundedVec<SafeResourceLocation, { COMMAND_RESOURCE_LIMIT }>,
    pub command_activity: CommandActivity,
    pub execution: ToolExecution,
    pub activity_id: Option<SageActivityId>,
}

pub(super) fn decode_tool_call(
    input: ToolCallDecodeInput,
) -> Result<crate::projection::ItemContent, StoreError> {
    let ToolCallDecodeInput {
        category,
        label,
        input_summary,
        output_summary,
        locations,
        command_activity,
        execution,
        activity_id,
    } = input;
    let pres = presentation(PresentationInput {
        category,
        label,
        locations,
        command_activity,
        execution,
        activity_id,
        input_summary: input_summary.as_ref().map(SafeText::as_str),
        output_summary: output_summary.as_ref().map(SafeText::as_str),
    })?;
    Ok(crate::projection::ItemContent::ToolCall {
        presentation: pres,
        input_summary,
        output_summary,
    })
}

pub(super) struct PresentationInput<'a> {
    pub category: ToolCategory,
    pub label: SafeText<512>,
    pub locations: BoundedVec<SafeResourceLocation, { COMMAND_RESOURCE_LIMIT }>,
    pub command_activity: CommandActivity,
    pub execution: ToolExecution,
    pub activity_id: Option<SageActivityId>,
    pub input_summary: Option<&'a str>,
    pub output_summary: Option<&'a str>,
}

struct FileChangeFields {
    additions: Option<u64>,
    deletions: Option<u64>,
    preview_hunk: Option<SafeText<8192>>,
    original_resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
}

fn extract_file_change(detail: Option<ToolDetail>) -> FileChangeFields {
    match detail {
        Some(ToolDetail::FileChange {
            additions,
            deletions,
            preview_hunk,
            original_resources,
            ..
        }) => FileChangeFields {
            additions,
            deletions,
            preview_hunk,
            original_resources,
        },
        _ => FileChangeFields {
            additions: None,
            deletions: None,
            preview_hunk: None,
            original_resources: BoundedVec::default(),
        },
    }
}

pub(super) fn presentation(input: PresentationInput<'_>) -> Result<ToolPresentation, StoreError> {
    let PresentationInput {
        category,
        label,
        locations,
        command_activity,
        execution,
        activity_id,
        input_summary,
        output_summary,
    } = input;
    let detail = execution.detail.map(|boxed| *boxed);
    if matches!(
        category,
        ToolCategory::Mcp | ToolCategory::Extension | ToolCategory::Other
    ) {
        let candidate_name = match &detail {
            Some(ToolDetail::Mcp { tool, .. }) => tool.as_str(),
            _ => label.as_str(),
        };
        if is_agents_spawn_or_message(candidate_name) {
            let child_id = extract_subthread_id(output_summary, input_summary)
                .and_then(|id| SageActivityId::parse(id).ok())
                .or(activity_id);
            let display_label =
                extract_subthread_title(candidate_name, input_summary, output_summary)
                    .and_then(|t| SafeText::new("label", t).ok())
                    .unwrap_or(label);
            return Ok(ToolPresentation::Subagent {
                label: display_label,
                activity_id: child_id,
                task_lifecycle: execution.task_lifecycle,
                origin: SubagentPresentationOrigin::SageRun,
            });
        }
    }
    Ok(match category {
        ToolCategory::Read => {
            let (line_start, line_end) = match detail {
                Some(ToolDetail::Read {
                    line_start,
                    line_end,
                }) => (line_start, line_end),
                _ => (None, None),
            };
            ToolPresentation::Read {
                label,
                resources: locations,
                line_start,
                line_end,
            }
        }
        ToolCategory::Edit => {
            let fc = extract_file_change(detail);
            ToolPresentation::Edit {
                label,
                resources: locations,
                additions: fc.additions,
                deletions: fc.deletions,
                preview_hunk: fc.preview_hunk,
            }
        }
        ToolCategory::Create => {
            let fc = extract_file_change(detail);
            ToolPresentation::Create {
                label,
                resources: locations,
                additions: fc.additions,
                deletions: fc.deletions,
                preview_hunk: fc.preview_hunk,
            }
        }
        ToolCategory::Delete => {
            let fc = extract_file_change(detail);
            ToolPresentation::Delete {
                label,
                resources: locations,
                additions: fc.additions,
                deletions: fc.deletions,
                preview_hunk: fc.preview_hunk,
            }
        }
        ToolCategory::Move => {
            let fc = extract_file_change(detail);
            ToolPresentation::Move {
                label,
                resources: locations,
                original_resources: fc.original_resources,
                additions: fc.additions,
                deletions: fc.deletions,
                preview_hunk: fc.preview_hunk,
            }
        }
        ToolCategory::List => {
            let entry_count = match detail {
                Some(ToolDetail::List { entry_count }) => entry_count,
                _ => None,
            };
            ToolPresentation::List {
                label,
                resources: locations,
                entry_count,
            }
        }
        ToolCategory::Execute => {
            let display_command = match detail {
                Some(ToolDetail::Execute { display_command }) => display_command,
                _ => None,
            };
            ToolPresentation::Execute {
                label,
                display_command,
                cwd: execution.cwd,
                exit_code: execution.exit_code,
                output_tail: execution.output_tail,
                output_truncated: execution.output_truncated,
                output_head: execution.output_head.map(|head| *head),
                output_total_bytes: execution.output_total_bytes,
                output_omitted_bytes: execution.output_omitted_bytes,
                output_omitted_lines: execution.output_omitted_lines,
                output_spill: execution.output_spill.map(|spill| *spill),
                resources: locations,
                activity: command_activity,
            }
        }
        ToolCategory::Search => {
            let (query_summary, match_count, truncated) = match detail {
                Some(ToolDetail::Search {
                    query,
                    match_count,
                    truncated,
                }) => (
                    SafeText::new("query", query.as_str()).map_err(contract)?,
                    match_count,
                    truncated,
                ),
                _ => (
                    SafeText::new("query", label.as_str()).map_err(contract)?,
                    None,
                    false,
                ),
            };
            ToolPresentation::Search {
                query_summary,
                label,
                resources: BoundedVec::new("resources", locations.as_slice().to_vec())
                    .map_err(contract)?,
                match_count,
                truncated,
            }
        }
        ToolCategory::Fetch => {
            let (url, title, content_type) = match detail {
                Some(ToolDetail::WebFetch {
                    url,
                    title,
                    content_type,
                }) => (
                    Some(SafeText::new("url", url.as_str()).map_err(contract)?),
                    title,
                    content_type,
                ),
                _ => (None, None, None),
            };
            ToolPresentation::Fetch {
                label,
                url,
                title,
                content_type,
            }
        }
        ToolCategory::WebSearch => {
            let (query, sources) = match detail {
                Some(ToolDetail::WebSearch { query, sources }) => (Some(query), sources),
                _ => (
                    None,
                    BoundedVec::new("sources", Vec::new()).map_err(contract)?,
                ),
            };
            ToolPresentation::WebSearch {
                label,
                query,
                sources,
            }
        }
        ToolCategory::ImageView => ToolPresentation::ImageView {
            label,
            resources: locations,
        },
        ToolCategory::Think => ToolPresentation::Think { label },
        ToolCategory::SwitchMode => {
            let (mode_id, mode_label, plan_markdown) = match detail {
                Some(ToolDetail::SwitchMode {
                    mode_id,
                    mode_label,
                    plan_markdown,
                }) => (
                    mode_id
                        .map(|id| SafeText::new("modeId", id.as_str()))
                        .transpose()
                        .map_err(contract)?,
                    mode_label
                        .map(|lbl| SafeText::new("modeLabel", lbl.as_str()))
                        .transpose()
                        .map_err(contract)?,
                    plan_markdown,
                ),
                _ => (None, None, None),
            };
            ToolPresentation::SwitchMode {
                label,
                mode_id,
                mode_label,
                plan_markdown,
            }
        }
        ToolCategory::Mcp => {
            let (server_label, tool_label, display_title, read_only) = match detail {
                Some(ToolDetail::Mcp {
                    server,
                    tool,
                    display_title,
                    read_only,
                }) => (
                    SafeText::new("server", server.as_str()).map_err(contract)?,
                    SafeText::new("tool", tool.as_str()).map_err(contract)?,
                    display_title,
                    read_only,
                ),
                _ => (
                    SafeText::new(
                        "server",
                        execution
                            .mcp_server
                            .as_ref()
                            .map_or("MCP", |server| server.as_str()),
                    )
                    .map_err(contract)?,
                    label.clone(),
                    None,
                    false,
                ),
            };
            ToolPresentation::Mcp {
                label,
                server_label,
                tool_label,
                display_title,
                read_only,
                progress: execution.progress.map(|progress| *progress),
            }
        }
        ToolCategory::Subagent => ToolPresentation::Subagent {
            label,
            activity_id,
            task_lifecycle: execution.task_lifecycle,
            origin: SubagentPresentationOrigin::Native,
        },
        ToolCategory::Extension => ToolPresentation::Other {
            label,
            raw_kind: Some(SafeText::new("rawKind", "extension").map_err(contract)?),
        },
        ToolCategory::Other => ToolPresentation::Other {
            label,
            raw_kind: None,
        },
    })
}

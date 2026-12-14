use crate::projection::ToolPresentation;
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText, SageActivityId},
    declared_test::CommandActivity,
    intent::{
        ExternalId, NormalizedPayload, SafeResourceLocation, ToolCategory, ToolDetail,
        ToolExecution,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;

use super::super::StoreError;

fn contract(_: sage_acp_protocol::contract::ContractError) -> StoreError {
    StoreError::Corrupt("projection contract")
}

fn clip_safe_text<const MAX: usize>(
    field: &'static str,
    value: Option<&SafeText<65536>>,
) -> Result<Option<SafeText<MAX>>, StoreError> {
    let Some(text) = value.map(SafeText::as_str).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let mut end = text.len().min(MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    SafeText::new(field, &text[..end])
        .map(Some)
        .map_err(contract)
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

struct FileChangeFields {
    additions: Option<u64>,
    deletions: Option<u64>,
    diff_item_id: Option<ExternalId>,
    preview_hunk: Option<SafeText<8192>>,
}

fn extract_file_change(detail: Option<ToolDetail>) -> FileChangeFields {
    match detail {
        Some(ToolDetail::FileChange {
            additions,
            deletions,
            diff_item_id,
            preview_hunk,
            ..
        }) => FileChangeFields {
            additions,
            deletions,
            diff_item_id,
            preview_hunk,
        },
        _ => FileChangeFields {
            additions: None,
            deletions: None,
            diff_item_id: None,
            preview_hunk: None,
        },
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Maps normalized tool call payload, detail, and execution fields into ToolPresentation"
)]
pub(super) fn presentation(
    category: ToolCategory,
    label: SafeText<512>,
    input_summary: Option<&SafeText<65536>>,
    output_summary: Option<&SafeText<65536>>,
    locations: BoundedVec<SafeResourceLocation, { COMMAND_RESOURCE_LIMIT }>,
    command_activity: CommandActivity,
    execution: ToolExecution,
    activity_id: Option<SageActivityId>,
) -> Result<ToolPresentation, StoreError> {
    let detail = execution.detail.map(|boxed| *boxed);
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
                diff_item_id: fc.diff_item_id,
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
                diff_item_id: fc.diff_item_id,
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
                diff_item_id: fc.diff_item_id,
                preview_hunk: fc.preview_hunk,
            }
        }
        ToolCategory::Move => {
            let fc = extract_file_change(detail);
            ToolPresentation::Move {
                label,
                resources: locations,
                original_resources: BoundedVec::new("originalResources", vec![])
                    .map_err(contract)?,
                additions: fc.additions,
                deletions: fc.deletions,
                diff_item_id: fc.diff_item_id,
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
            let display_command = execution.display_command.map(|cmd| *cmd).or(match detail {
                Some(ToolDetail::Execute { display_command }) => display_command,
                _ => None,
            });
            ToolPresentation::Execute {
                label,
                display_command,
                summary: clip_safe_text("summary", input_summary)?,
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
                summary: clip_safe_text("summary", output_summary.or(input_summary))?,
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
        ToolCategory::Think => ToolPresentation::Think {
            label,
            summary: clip_safe_text("summary", output_summary.or(input_summary))?,
        },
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
                arguments_summary: clip_safe_text("argumentsSummary", input_summary)?,
                result_summary: clip_safe_text("resultSummary", output_summary)?,
                progress: execution.progress.map(|progress| *progress),
            }
        }
        ToolCategory::Subagent => ToolPresentation::Subagent {
            label,
            activity_id,
            task_lifecycle: execution.task_lifecycle,
        },
        ToolCategory::Extension => ToolPresentation::Other {
            label,
            raw_kind: Some(SafeText::new("rawKind", "extension").map_err(contract)?),
            summary: clip_safe_text("summary", output_summary.or(input_summary))?,
        },
        ToolCategory::Other => ToolPresentation::Other {
            label,
            raw_kind: None,
            summary: clip_safe_text("summary", output_summary.or(input_summary))?,
        },
    })
}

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

pub(super) struct ToolCall<'a> {
    pub category: ToolCategory,
    pub label: SafeText<512>,
    pub locations: BoundedVec<SafeResourceLocation, { COMMAND_RESOURCE_LIMIT }>,
    pub command_activity: CommandActivity,
    pub execution: ToolExecution,
    pub activity_id: Option<SageActivityId>,
    pub input_summary: Option<&'a str>,
    pub output_summary: Option<&'a str>,
}

pub(super) fn presentation(call: ToolCall<'_>) -> Result<ToolPresentation, StoreError> {
    let ToolCall {
        category,
        label,
        locations: resources,
        command_activity,
        execution,
        activity_id,
        input_summary,
        output_summary,
    } = call;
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
    Ok(match (category, detail) {
        (ToolCategory::Read, detail) => {
            let (line_start, line_end) = match detail {
                Some(ToolDetail::Read {
                    line_start,
                    line_end,
                }) => (line_start, line_end),
                _ => (None, None),
            };
            ToolPresentation::Read {
                label,
                resources,
                line_start,
                line_end,
            }
        }
        (
            ToolCategory::Edit | ToolCategory::Create | ToolCategory::Delete | ToolCategory::Move,
            detail,
        ) => {
            let (additions, deletions, preview_hunk, original_resources) = match detail {
                Some(ToolDetail::FileChange {
                    additions,
                    deletions,
                    preview_hunk,
                    original_resources,
                    ..
                }) => (additions, deletions, preview_hunk, original_resources),
                _ => (None, None, None, BoundedVec::default()),
            };
            match category {
                ToolCategory::Edit => ToolPresentation::Edit {
                    label,
                    resources,
                    additions,
                    deletions,
                    preview_hunk,
                },
                ToolCategory::Create => ToolPresentation::Create {
                    label,
                    resources,
                    additions,
                    deletions,
                    preview_hunk,
                },
                ToolCategory::Delete => ToolPresentation::Delete {
                    label,
                    resources,
                    additions,
                    deletions,
                    preview_hunk,
                },
                _ => ToolPresentation::Move {
                    label,
                    resources,
                    original_resources,
                    additions,
                    deletions,
                    preview_hunk,
                },
            }
        }
        (ToolCategory::List, detail) => ToolPresentation::List {
            label,
            resources,
            entry_count: match detail {
                Some(ToolDetail::List { entry_count }) => entry_count,
                _ => None,
            },
        },
        (ToolCategory::Execute, detail) => ToolPresentation::Execute {
            label,
            display_command: match detail {
                Some(ToolDetail::Execute { display_command }) => display_command,
                _ => None,
            },
            cwd: execution.cwd,
            exit_code: execution.exit_code,
            output_tail: execution.output_tail,
            output_truncated: execution.output_truncated,
            output_head: execution.output_head.map(|head| *head),
            output_total_bytes: execution.output_total_bytes,
            output_omitted_bytes: execution.output_omitted_bytes,
            output_omitted_lines: execution.output_omitted_lines,
            output_spill: execution.output_spill.map(|spill| *spill),
            resources,
            activity: command_activity,
        },
        (ToolCategory::Search, detail) => {
            let (query, match_count, truncated) = match &detail {
                Some(ToolDetail::Search {
                    query,
                    match_count,
                    truncated,
                }) => (query.as_str(), *match_count, *truncated),
                _ => (label.as_str(), None, false),
            };
            ToolPresentation::Search {
                query_summary: text("query", query)?,
                label,
                resources: BoundedVec::new("resources", resources.as_slice().to_vec())
                    .map_err(contract)?,
                match_count,
                truncated,
            }
        }
        (
            ToolCategory::Fetch,
            Some(ToolDetail::WebFetch {
                url,
                title,
                content_type,
            }),
        ) => ToolPresentation::Fetch {
            label,
            url: Some(text("url", url.as_str())?),
            title,
            content_type,
        },
        (ToolCategory::Fetch, _) => ToolPresentation::Fetch {
            label,
            url: None,
            title: None,
            content_type: None,
        },
        (ToolCategory::WebSearch, detail) => {
            let (query, sources) = match detail {
                Some(ToolDetail::WebSearch { query, sources }) => (Some(query), sources),
                _ => (None, BoundedVec::default()),
            };
            ToolPresentation::WebSearch {
                label,
                query,
                sources,
            }
        }
        (ToolCategory::ImageView, _) => ToolPresentation::ImageView { label, resources },
        (ToolCategory::Think, _) => ToolPresentation::Think { label },
        (
            ToolCategory::SwitchMode,
            Some(ToolDetail::SwitchMode {
                mode_id,
                mode_label,
                plan_markdown,
            }),
        ) => ToolPresentation::SwitchMode {
            label,
            mode_id: mode_id.map(|id| text("modeId", id.as_str())).transpose()?,
            mode_label: mode_label
                .map(|label| text("modeLabel", label.as_str()))
                .transpose()?,
            plan_markdown,
        },
        (ToolCategory::SwitchMode, _) => ToolPresentation::SwitchMode {
            label,
            mode_id: None,
            mode_label: None,
            plan_markdown: None,
        },
        (ToolCategory::Mcp, detail) => {
            let (server_label, tool_label, display_title, read_only) = match detail {
                Some(ToolDetail::Mcp {
                    server,
                    tool,
                    display_title,
                    read_only,
                }) => (
                    text("server", server.as_str())?,
                    text("tool", tool.as_str())?,
                    display_title,
                    read_only,
                ),
                _ => {
                    let server = execution.mcp_server.as_ref();
                    let server = server.map_or("MCP", |server| server.as_str());
                    (text("server", server)?, label.clone(), None, false)
                }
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
        (ToolCategory::Subagent, _) => ToolPresentation::Subagent {
            label,
            activity_id,
            task_lifecycle: execution.task_lifecycle,
            origin: SubagentPresentationOrigin::Native,
        },
        (ToolCategory::Extension, _) => ToolPresentation::Other {
            label,
            raw_kind: Some(text("rawKind", "extension")?),
        },
        (ToolCategory::Other, _) => ToolPresentation::Other {
            label,
            raw_kind: None,
        },
    })
}

fn text<const N: usize>(field: &'static str, value: &str) -> Result<SafeText<N>, StoreError> {
    SafeText::new(field, value).map_err(contract)
}

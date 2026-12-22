//! Unified collapsible tool-turn dispatcher, grouped family runs, and live shimmering Shell rows.

use gpui::{AnyElement, Entity};
use sage_acp_protocol::contract::SafeText;
use sage_acp_store::{ItemProjection, ToolPresentation};

use super::ChatPane;
use super::artifact_card::{ArtifactCardRenderCtx, render_inline_artifact_card};
use super::display_prefs::ToolRowEnv;
use super::plan_card::{SwitchModeRowProps, render_switch_mode_row};
use super::shell_card::{ShellRowProps, render_shell_row};
use super::subagent_row::{SubagentRenderCtx, SubagentToolRowInput, render_subagent_tool_item};
use super::tool_extra::render_think_row;
use super::tool_net_rows::{render_mcp_row, render_other_row, render_web_row};
use super::tool_rows::{
    effective_search_query, effective_shell_command_and_input, render_edit_row,
    render_image_view_row, render_read_row, render_search_row,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

fn opt_str<const N: usize>(value: &Option<SafeText<N>>) -> Option<&str> {
    value.as_ref().map(SafeText::as_str)
}

pub(super) struct ToolItemProps<'a> {
    pub slot_tag: &'a str,
    pub item: &'a ItemProjection,
    pub chat_id: Option<&'a str>,
    pub harness_id: Option<&'a str>,
    pub presentation: &'a ToolPresentation,
    pub input_summary: Option<&'a str>,
    pub output_summary: Option<&'a str>,
    pub turn_items: &'a [ItemProjection],
    pub subagent_ctx: &'a SubagentRenderCtx,
    pub artifact_ctx: &'a ArtifactCardRenderCtx<'a>,
    pub shell_expanded: bool,
    pub shell_default_expanded: bool,
    pub shimmer_phase: f32,
}

pub(super) fn render_tool_item(
    props: &ToolItemProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let item_id = props.item.id.as_str();
    let (slot_tag, item, tool_state) = (props.slot_tag, props.item, props.item.tool_state);
    let (input_summary, output_summary) = (props.input_summary, props.output_summary);
    let env = ToolRowEnv {
        slot_tag,
        item_id,
        tool_state,
        input_summary,
        output_summary,
        detail_expanded: props.shell_expanded,
        detail_default_expanded: props.shell_default_expanded,
        shimmer_phase: props.shimmer_phase,
        pane,
        state,
        palette,
    };
    let presentation = props.presentation;
    match presentation {
        ToolPresentation::Subagent {
            label,
            activity_id,
            origin,
            ..
        } => render_subagent_tool_item(
            &SubagentToolRowInput {
                slot_tag,
                item,
                chat_id: props.chat_id,
                harness_id: props.harness_id,
                label: label.as_str(),
                activity_id: activity_id.as_ref(),
                origin: *origin,
                summary: output_summary.or(input_summary).unwrap_or(""),
                turn_items: props.turn_items,
                subagent_ctx: props.subagent_ctx,
            },
            state,
            palette,
        ),
        ToolPresentation::Execute {
            label,
            display_command,
            exit_code,
            output_head,
            output_tail,
            output_omitted_lines,
            ..
        } => {
            let (resolved_label, resolved_input) = effective_shell_command_and_input(
                opt_str(display_command),
                label.as_str(),
                input_summary,
            );
            render_shell_row(
                &ShellRowProps {
                    slot_tag,
                    item_id,
                    label: resolved_label.as_ref(),
                    input_summary: resolved_input.as_deref(),
                    output_summary,
                    exit_code: *exit_code,
                    output_head: opt_str(output_head),
                    output_tail: opt_str(output_tail),
                    output_omitted_lines: *output_omitted_lines,
                    tool_state,
                    shell_expanded: props.shell_expanded,
                    shell_default_expanded: props.shell_default_expanded,
                    shimmer_phase: props.shimmer_phase,
                },
                pane,
                palette,
            )
        }
        ToolPresentation::Read {
            label, resources, ..
        }
        | ToolPresentation::List {
            label, resources, ..
        } => {
            let prefix = if matches!(presentation, ToolPresentation::List { .. }) {
                "list"
            } else {
                "read"
            };
            render_read_row(
                format!("{prefix}-{slot_tag}-{item_id}"),
                label.as_str(),
                resources.as_slice(),
                &env,
            )
        }
        ToolPresentation::Edit {
            label, resources, ..
        }
        | ToolPresentation::Create {
            label, resources, ..
        }
        | ToolPresentation::Delete {
            label, resources, ..
        }
        | ToolPresentation::Move {
            label, resources, ..
        } => {
            let (prefix, verbs) = match presentation {
                ToolPresentation::Create { .. } => ("create", ("Created", "Creating")),
                ToolPresentation::Delete { .. } => ("del", ("Deleted", "Deleting")),
                ToolPresentation::Move { .. } => ("mov", ("Moved", "Moving")),
                _ => ("edit", ("Edited", "Editing")),
            };
            render_edit_row(
                format!("{prefix}-{slot_tag}-{item_id}"),
                verbs,
                label.as_str(),
                resources.as_slice(),
                &env,
            )
        }
        ToolPresentation::Search {
            label,
            query_summary,
            resources,
            match_count,
            ..
        } => render_search_row(
            format!("srch-{slot_tag}-{item_id}"),
            label.as_str(),
            effective_search_query(query_summary.as_str(), input_summary),
            resources.as_slice(),
            *match_count,
            &env,
        ),
        ToolPresentation::Mcp {
            server_label,
            tool_label,
            display_title,
            progress,
            ..
        } => {
            if let Some(card) = render_inline_artifact_card(
                slot_tag,
                item,
                props.shimmer_phase,
                props.artifact_ctx,
                state,
                palette,
            ) {
                return card;
            }
            render_mcp_row(
                server_label.as_str(),
                opt_str(display_title).unwrap_or(tool_label.as_str()),
                input_summary,
                output_summary,
                opt_str(progress),
                &env,
            )
        }
        ToolPresentation::WebSearch { label, .. } => {
            let display = match input_summary.map(str::trim).filter(|s| !s.is_empty()) {
                Some(q) if label.as_str().eq_ignore_ascii_case("Web search") => {
                    format!("Web search: {q}")
                }
                _ => label.as_str().to_owned(),
            };
            render_web_row(&display, output_summary, &env)
        }
        ToolPresentation::Fetch { label, url, .. } => render_web_row(
            opt_str(url)
                .or_else(|| input_summary.filter(|s| !s.trim().is_empty()))
                .unwrap_or(label.as_str()),
            output_summary,
            &env,
        ),
        ToolPresentation::ImageView { label, resources } => render_image_view_row(
            format!("img-{slot_tag}-{item_id}"),
            label.as_str(),
            resources.as_slice(),
            &env,
        ),
        ToolPresentation::Think { label } => render_think_row(
            label.as_str(),
            output_summary.or(input_summary),
            tool_state,
            props.shimmer_phase,
            palette,
        ),
        ToolPresentation::SwitchMode {
            label,
            mode_id,
            mode_label,
            plan_markdown,
        } => {
            // P3-5: pair each SwitchMode plan card with its own nearest plan-approval request
            // (after this item before the next SwitchMode), never blindly grabbing the last one.
            let self_pos = props
                .turn_items
                .iter()
                .position(|it| it.id.as_str() == item_id);
            let search_slice = match self_pos {
                Some(idx) => {
                    let tail = &props.turn_items[idx + 1..];
                    let end = tail
                        .iter()
                        .position(|it| {
                            matches!(
                                &it.content,
                                sage_acp_store::ItemContent::ToolCall {
                                    presentation: ToolPresentation::SwitchMode { .. },
                                    ..
                                }
                            )
                        })
                        .unwrap_or(tail.len());
                    &tail[..end]
                }
                None => props.turn_items,
            };
            let plan_decision = search_slice
                .iter()
                .find_map(|it| match &it.content {
                    sage_acp_store::ItemContent::PermissionRequest {
                        is_plan_approval,
                        summary,
                        state,
                        ..
                    } if super::approval::is_plan_approval_card(
                        *is_plan_approval,
                        summary.as_str(),
                    ) =>
                    {
                        Some(*state)
                    }
                    _ => None,
                })
                .or_else(|| {
                    props
                        .turn_items
                        .iter()
                        .take(self_pos.unwrap_or(0))
                        .rev()
                        .find_map(|it| match &it.content {
                            sage_acp_store::ItemContent::PermissionRequest {
                                is_plan_approval,
                                summary,
                                state,
                                ..
                            } if super::approval::is_plan_approval_card(
                                *is_plan_approval,
                                summary.as_str(),
                            ) =>
                            {
                                Some(*state)
                            }
                            _ => None,
                        })
                });
            render_switch_mode_row(
                SwitchModeRowProps {
                    id: format!("switch-{slot_tag}-{item_id}"),
                    label: label.as_str(),
                    mode_label: opt_str(mode_label),
                    mode_id: opt_str(mode_id),
                    plan_markdown: opt_str(plan_markdown),
                    detail: input_summary,
                    tool_state,
                    plan_decision,
                },
                palette,
            )
        }
        ToolPresentation::Other { label, raw_kind } => {
            if let Some(card) = render_inline_artifact_card(
                slot_tag,
                item,
                props.shimmer_phase,
                props.artifact_ctx,
                state,
                palette,
            ) {
                return card;
            }
            render_other_row(
                label.as_str(),
                opt_str(raw_kind),
                input_summary,
                output_summary,
                &env,
            )
        }
    }
}

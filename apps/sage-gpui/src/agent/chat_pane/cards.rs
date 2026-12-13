//! Unified collapsible tool-turn dispatcher, grouped family runs, and live shimmering Shell rows.

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_domain::harness::HarnessBrand;

use super::ChatPane;
use super::format::{ToolRunGroup, format_work_duration};
use super::rollup::{family_icon, group_summary_label};
use super::shell_card::{ShellRowProps, render_shell_row};
use super::shimmer::render_shimmer_text;
use super::subagent_view::{SubagentRowProps, render_subagent_row};
use super::tool_extra::{
    render_switch_mode_row, render_think_row, render_tool_output_summary,
    resolve_subagent_child_binding,
};
use super::tool_net_rows::{render_mcp_row, render_web_row};
use super::tool_rows::{
    ToolRowEnv, is_tool_live, render_edit_row, render_read_row, render_search_row,
};
use crate::agent::render_tool_row;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub(super) struct ToolItemProps<'a> {
    pub slot_tag: &'a str,
    pub item: &'a ItemProjection,
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub presentation: &'a ToolPresentation,
    pub output_summary: Option<&'a str>,
    pub turn_items: &'a [ItemProjection],
    pub shell_expanded: bool,
    pub shimmer_phase: f32,
}

pub(super) fn render_tool_item(
    props: &ToolItemProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let ToolItemProps {
        slot_tag,
        item,
        chat_id,
        harness_brand,
        presentation,
        output_summary,
        turn_items,
        shell_expanded,
        shimmer_phase,
    } = *props;
    let item_id = item.id.as_str();
    let created_at = item.created_at;
    let ended_at = item.terminal_at.unwrap_or(item.updated_at);
    let tool_state = item.tool_state;
    let env = ToolRowEnv {
        tool_state,
        output_summary,
        shimmer_phase,
        state,
        palette,
    };
    match presentation {
        ToolPresentation::Subagent {
            label, activity_id, ..
        } => {
            let live = is_tool_live(tool_state);
            let dur = format_work_duration(created_at, ended_at);
            let resolved = resolve_subagent_child_binding(
                turn_items,
                item,
                activity_id.as_ref(),
                label.as_str(),
            );
            let (target_item_id, child_thread_id) = match resolved {
                Some((col_id, child_id)) => (col_id, Some(child_id)),
                None => (item_id, None),
            };
            render_subagent_row(
                &SubagentRowProps {
                    id: format!("sub-tool-{slot_tag}-{item_id}"),
                    parent_chat_id: chat_id,
                    item_id: target_item_id,
                    child_thread_id,
                    role_label: label.as_str(),
                    summary: output_summary.unwrap_or(""),
                    status_tag: if live {
                        Some("running")
                    } else {
                        dur.as_deref()
                    },
                    brand: harness_brand,
                    model: None,
                },
                state,
                palette,
            )
        }
        ToolPresentation::Execute {
            label,
            summary,
            exit_code,
            output_head,
            output_tail,
            output_omitted_lines,
            ..
        } => render_shell_row(
            &ShellRowProps {
                slot_tag,
                item_id,
                label: label.as_str(),
                summary: summary.as_ref().map(|s| s.as_str()),
                output_summary,
                exit_code: *exit_code,
                output_head: output_head.as_ref().map(|s| s.as_str()),
                output_tail: output_tail.as_ref().map(|s| s.as_str()),
                output_omitted_lines: *output_omitted_lines,
                tool_state,
                shell_expanded,
                shimmer_phase,
            },
            pane,
            palette,
        ),
        ToolPresentation::Read { label, resources } => render_read_row(
            format!("read-{slot_tag}-{item_id}"),
            label.as_str(),
            resources.as_slice(),
            &env,
        ),
        ToolPresentation::Edit { label, resources } => render_edit_row(
            format!("edit-{slot_tag}-{item_id}"),
            ("Edited", "Editing"),
            label.as_str(),
            resources.as_slice(),
            &env,
        ),
        ToolPresentation::Delete { label, resources } => render_edit_row(
            format!("del-{slot_tag}-{item_id}"),
            ("Deleted", "Deleting"),
            label.as_str(),
            resources.as_slice(),
            &env,
        ),
        ToolPresentation::Move {
            label, resources, ..
        } => render_edit_row(
            format!("mov-{slot_tag}-{item_id}"),
            ("Moved", "Moving"),
            label.as_str(),
            resources.as_slice(),
            &env,
        ),
        ToolPresentation::Search {
            label,
            query_summary,
            resources,
            match_count,
            ..
        } => render_search_row(
            format!("srch-{slot_tag}-{item_id}"),
            label.as_str(),
            query_summary.as_str(),
            resources.as_slice(),
            *match_count,
            &env,
        ),
        ToolPresentation::Mcp {
            server_label,
            tool_label,
            arguments_summary,
            result_summary,
            progress,
            ..
        } => render_mcp_row(
            server_label.as_str(),
            tool_label.as_str(),
            arguments_summary.as_ref().map(|s| s.as_str()),
            result_summary.as_ref().map(|s| s.as_str()),
            progress.as_ref().map(|s| s.as_str()),
            &env,
        ),
        ToolPresentation::WebSearch { label } => render_web_row(label.as_str(), None, &env),
        ToolPresentation::Fetch {
            label,
            url,
            summary,
        } => render_web_row(
            url.as_ref().map(|u| u.as_str()).unwrap_or(label.as_str()),
            summary.as_ref().map(|s| s.as_str()),
            &env,
        ),
        ToolPresentation::Think { label, summary } => render_think_row(
            label.as_str(),
            summary.as_ref().map(|s| s.as_str()).or(output_summary),
            tool_state,
            shimmer_phase,
            palette,
        ),
        ToolPresentation::SwitchMode {
            label,
            mode_id,
            mode_label,
        } => render_switch_mode_row(
            label.as_str(),
            mode_label.as_ref().map(|s| s.as_str()),
            mode_id.as_ref().map(|s| s.as_str()),
            tool_state,
            palette,
        ),
        _ => {
            let row = render_tool_row(presentation, tool_state, palette);
            let failed = tool_state == Some(ToolState::Failed);
            if let Some(sum) = output_summary.filter(|s| !s.trim().is_empty())
                && failed
            {
                v_flex()
                    .gap(px(3.0))
                    .child(row)
                    .child(render_tool_output_summary(sum, true, palette))
                    .into_any_element()
            } else {
                row.into_any_element()
            }
        }
    }
}

pub(super) struct ToolGroupRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub live: bool,
    pub shimmer_phase: f32,
    pub turn_items: &'a [ItemProjection],
}

pub(super) fn render_tool_group(
    pane_ref: &ChatPane,
    group_key: String,
    group: &ToolRunGroup<'_>,
    ctx: &ToolGroupRenderCtx<'_>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    let render_one = |item: &ItemProjection| {
        if let ItemContent::ToolCall {
            presentation,
            output_summary,
            ..
        } = &item.content
        {
            let sh_key = format!("{slot_tag}-sh-{}", item.id.as_str());
            let sh_open = pane_ref.expanded_shells.contains(&sh_key);
            render_tool_item(
                &ToolItemProps {
                    slot_tag,
                    item,
                    chat_id: ctx.chat_id,
                    harness_brand: ctx.harness_brand,
                    presentation,
                    output_summary: output_summary.as_ref().map(|s| s.as_str()),
                    turn_items: ctx.turn_items,
                    shell_expanded: sh_open,
                    shimmer_phase: ctx.shimmer_phase,
                },
                pane,
                &pane_ref.state,
                palette,
            )
        } else {
            div().into_any_element()
        }
    };
    if group.items.len() == 1 {
        return render_one(group.items[0]);
    }
    let group_live = ctx.live || group.items.iter().any(|it| is_tool_live(it.tool_state));
    // Auto-show active running rows in real time while still letting the user collapse them.
    let open = if group_live {
        !pane_ref.collapsed_live_tool_groups.contains(&group_key)
    } else {
        pane_ref.expanded_tool_groups.contains(&group_key)
    };
    let label = group_summary_label(group, group_live);
    let hover = palette.row_hover;
    let (toggle_pane, toggle_key) = (pane.clone(), group_key.clone());
    let glow = if palette.is_dark {
        hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    };
    let label_base = if group_live {
        palette.text_muted
    } else {
        palette.text_secondary
    };

    let mut box_el = v_flex().w_full().min_w_0().gap(px(2.0)).child(
        h_flex()
            .id(SharedString::from(group_key))
            .h(px(26.0))
            .px(px(4.0))
            .gap(px(7.0))
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                toggle_pane.update(cx, |this, cx| {
                    if group_live {
                        if !this.collapsed_live_tool_groups.remove(&toggle_key) {
                            this.collapsed_live_tool_groups.insert(toggle_key.clone());
                        }
                    } else if !this.expanded_tool_groups.remove(&toggle_key) {
                        this.expanded_tool_groups.insert(toggle_key.clone());
                    }
                    cx.notify();
                });
            })
            .child(
                Icon::new(family_icon(group.family))
                    .size(px(14.0))
                    .text_color(if group_live {
                        palette.accent
                    } else {
                        palette.text_muted
                    }),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(label_base)
                    .child(render_shimmer_text(
                        &label,
                        group_live,
                        ctx.shimmer_phase,
                        label_base,
                        glow,
                    )),
            )
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(11.0))
                .text_color(palette.text_dim),
            ),
    );
    if open {
        let mut inner = v_flex()
            .flex_1()
            .min_w_0()
            .pl(px(13.5))
            .border_l_1()
            .border_color(palette.hairline)
            .gap(px(3.0));
        for item in &group.items {
            inner = inner.child(render_one(item));
        }
        box_el = box_el.child(h_flex().w_full().min_w_0().pl(px(10.5)).child(inner));
    }
    box_el.into_any_element()
}

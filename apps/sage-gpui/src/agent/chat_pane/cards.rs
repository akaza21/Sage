//! Unified collapsible tool-turn dispatcher, grouped family runs, and live shimmering Shell rows.

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::contract::SafeText;
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::ChatPane;
use super::display_prefs::{
    ToolRowEnv, default_tool_expanded, default_tool_group_expanded, family_icon,
    group_summary_label, is_tool_live, resolve_disclosure, toggle_disclosure,
};
use super::format::{ToolRunGroup, format_work_duration, is_mcp_tool_label};
use super::shell_card::{ShellRowProps, render_shell_row};
use super::shimmer::render_shimmer_text;
use super::subagent_view::{SubagentRowProps, render_subagent_row};
use super::tool_extra::{render_switch_mode_row, render_think_row, resolve_subagent_child_binding};
use super::tool_net_rows::{render_mcp_row, render_other_row, render_web_row};
use super::tool_rows::{
    effective_search_query, effective_shell_command_and_input, render_edit_row,
    render_image_view_row, render_read_row, render_search_row,
};
use crate::agent::render_tool_row;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

fn opt_str<const N: usize>(value: &Option<SafeText<N>>) -> Option<&str> {
    value.as_ref().map(SafeText::as_str)
}

pub(super) struct ToolItemProps<'a> {
    pub slot_tag: &'a str,
    pub item: &'a ItemProjection,
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub presentation: &'a ToolPresentation,
    pub input_summary: Option<&'a str>,
    pub output_summary: Option<&'a str>,
    pub turn_items: &'a [ItemProjection],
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
    let ended_at = props.item.terminal_at.unwrap_or(props.item.updated_at);
    let (slot_tag, item, tool_state) = (props.slot_tag, props.item, props.item.tool_state);
    let created_at = item.created_at;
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
            label, activity_id, ..
        } => {
            let dur = format_work_duration(created_at, ended_at);
            let (target_item_id, child_thread_id) = resolve_subagent_child_binding(
                props.turn_items,
                item,
                activity_id.as_ref(),
                label.as_str(),
            )
            .map_or((item_id, None), |(col_id, child_id)| {
                (col_id, Some(child_id))
            });
            render_subagent_row(
                &SubagentRowProps {
                    id: format!("sub-tool-{slot_tag}-{item_id}"),
                    parent_chat_id: props.chat_id,
                    item_id: target_item_id,
                    child_thread_id,
                    role_label: label.as_str(),
                    summary: output_summary.or(input_summary).unwrap_or(""),
                    status_tag: is_tool_live(tool_state)
                        .then_some("running")
                        .or(dur.as_deref()),
                    brand: props.harness_brand,
                    model: None,
                },
                state,
                palette,
            )
        }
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
        } => render_mcp_row(
            server_label.as_str(),
            opt_str(display_title).unwrap_or(tool_label.as_str()),
            input_summary,
            output_summary,
            opt_str(progress),
            &env,
        ),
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
            ..
        } => render_switch_mode_row(
            label.as_str(),
            opt_str(mode_label),
            opt_str(mode_id),
            input_summary,
            tool_state,
            palette,
        ),
        ToolPresentation::Other { label, raw_kind } => {
            if raw_kind.is_none()
                && !is_mcp_tool_label(label.as_str())
                && input_summary.is_none_or(|s| s.trim().is_empty())
                && output_summary.is_none_or(|s| s.trim().is_empty())
                && !is_tool_live(tool_state)
            {
                render_tool_row(presentation, tool_state, palette).into_any_element()
            } else {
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
}

pub(super) struct ToolGroupRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub live: bool,
    pub shimmer_phase: f32,
    pub transcript_display: TranscriptDisplayPrefs,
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
            input_summary,
            output_summary,
        } = &item.content
        {
            let sh_key = format!("{slot_tag}-sh-{}", item.id.as_str());
            let sh_default =
                default_tool_expanded(presentation, item.tool_state, ctx.transcript_display);
            let sh_open = resolve_disclosure(&pane_ref.shell_overrides, &sh_key, sh_default);
            render_tool_item(
                &ToolItemProps {
                    slot_tag,
                    item,
                    chat_id: ctx.chat_id,
                    harness_brand: ctx.harness_brand,
                    presentation,
                    input_summary: input_summary.as_ref().map(|s| s.as_str()),
                    output_summary: output_summary.as_ref().map(|s| s.as_str()),
                    turn_items: ctx.turn_items,
                    shell_expanded: sh_open,
                    shell_default_expanded: sh_default,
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
    let default_open = default_tool_group_expanded(ctx.transcript_display, group_live);
    let open = resolve_disclosure(&pane_ref.tool_group_overrides, &group_key, default_open);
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
    let icon_color = if group_live {
        palette.accent
    } else {
        palette.text_muted
    };
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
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
                    toggle_disclosure(&mut this.tool_group_overrides, &toggle_key, default_open);
                    cx.notify();
                });
            })
            .child(
                Icon::new(family_icon(group.family))
                    .size(px(14.0))
                    .text_color(icon_color),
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
                Icon::new(chevron)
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

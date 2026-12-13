//! Unified collapsible tool-turn dispatcher, grouped family runs, and live shimmering Shell rows.

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, ToolPresentation};
use sage_domain::harness::HarnessBrand;

use super::ChatPane;
use super::format::{ToolFamily, ToolRunGroup, format_work_duration};
use super::shell_card::{ShellRowProps, render_shell_row};
use super::shimmer::render_shimmer_text;
use super::subagent_view::{SubagentRowProps, render_subagent_row};
use super::tool_rows::{
    ToolRowEnv, is_tool_live, render_edit_row, render_mcp_row, render_read_row, render_search_row,
    render_web_row,
};
use crate::agent::render_tool_row;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

fn family_icon(family: ToolFamily) -> AssetIcon {
    match family {
        ToolFamily::Shell => AssetIcon::Terminal,
        ToolFamily::Explored => AssetIcon::Eye,
        ToolFamily::Edited => AssetIcon::FileDiff,
        ToolFamily::Web => AssetIcon::Globe,
        ToolFamily::Mcp | ToolFamily::Other => AssetIcon::Wrench,
        ToolFamily::Subagents => AssetIcon::Bot,
    }
}

pub(super) struct ToolItemProps<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub created_at: i64,
    pub ended_at: i64,
    pub presentation: &'a ToolPresentation,
    pub tool_state: Option<ToolState>,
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
        item_id,
        chat_id,
        harness_brand,
        created_at,
        ended_at,
        presentation,
        tool_state,
        shell_expanded,
        shimmer_phase,
    } = *props;
    match presentation {
        ToolPresentation::Subagent { label, .. } => {
            let live = is_tool_live(tool_state);
            let dur = format_work_duration(created_at, ended_at);
            render_subagent_row(
                &SubagentRowProps {
                    id: format!("sub-tool-{slot_tag}-{item_id}"),
                    parent_chat_id: chat_id,
                    item_id,
                    child_thread_id: None,
                    role_label: label.as_str(),
                    summary: "",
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
            &ToolRowEnv {
                tool_state,
                shimmer_phase,
                state,
                palette,
            },
        ),
        ToolPresentation::Edit { label, resources } => render_edit_row(
            format!("edit-{slot_tag}-{item_id}"),
            ("Edited", "Editing"),
            label.as_str(),
            resources.as_slice(),
            &ToolRowEnv {
                tool_state,
                shimmer_phase,
                state,
                palette,
            },
        ),
        ToolPresentation::Delete { label, resources } => render_edit_row(
            format!("del-{slot_tag}-{item_id}"),
            ("Deleted", "Deleting"),
            label.as_str(),
            resources.as_slice(),
            &ToolRowEnv {
                tool_state,
                shimmer_phase,
                state,
                palette,
            },
        ),
        ToolPresentation::Move {
            label, resources, ..
        } => render_edit_row(
            format!("mov-{slot_tag}-{item_id}"),
            ("Moved", "Moving"),
            label.as_str(),
            resources.as_slice(),
            &ToolRowEnv {
                tool_state,
                shimmer_phase,
                state,
                palette,
            },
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
            &ToolRowEnv {
                tool_state,
                shimmer_phase,
                state,
                palette,
            },
        ),
        ToolPresentation::Mcp {
            server_label,
            tool_label,
            arguments_summary,
            result_summary,
            ..
        } => render_mcp_row(
            server_label.as_str(),
            tool_label.as_str(),
            arguments_summary.as_ref().map(|s| s.as_str()),
            result_summary.as_ref().map(|s| s.as_str()),
            tool_state,
            shimmer_phase,
            palette,
        ),
        ToolPresentation::WebSearch { label } => {
            render_web_row(label.as_str(), None, tool_state, shimmer_phase, palette)
        }
        ToolPresentation::Fetch {
            label,
            url,
            summary,
        } => render_web_row(
            url.as_ref().map(|u| u.as_str()).unwrap_or(label.as_str()),
            summary.as_ref().map(|s| s.as_str()),
            tool_state,
            shimmer_phase,
            palette,
        ),
        _ => render_tool_row(presentation, tool_state, palette).into_any_element(),
    }
}

pub(super) struct ToolGroupRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub live: bool,
    pub shimmer_phase: f32,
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
    let render_one = |item: &sage_acp_store::ItemProjection| {
        if let ItemContent::ToolCall { presentation, .. } = &item.content {
            let sh_key = format!("{slot_tag}-sh-{}", item.id.as_str());
            let sh_open = pane_ref.expanded_shells.contains(&sh_key);
            render_tool_item(
                &ToolItemProps {
                    slot_tag,
                    item_id: item.id.as_str(),
                    chat_id: ctx.chat_id,
                    harness_brand: ctx.harness_brand,
                    created_at: item.created_at,
                    ended_at: item.terminal_at.unwrap_or(item.updated_at),
                    presentation,
                    tool_state: item.tool_state,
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

fn group_summary_label(group: &ToolRunGroup<'_>, live: bool) -> String {
    if live {
        return match group.family {
            ToolFamily::Edited => format!("Editing {} files…", group.items.len()),
            ToolFamily::Explored => format!("Exploring {} files…", group.items.len()),
            ToolFamily::Web => format!("Searching the web ({})…", group.items.len()),
            ToolFamily::Shell => format!("Running {} commands…", group.items.len()),
            ToolFamily::Subagents => format!("Running {} subagents…", group.items.len()),
            ToolFamily::Mcp => format!("Calling {} MCP tools…", group.items.len()),
            ToolFamily::Other => format!("Running {} tools…", group.items.len()),
        };
    }
    if group.family == ToolFamily::Explored {
        let (mut reads, mut searches) = (0usize, 0usize);
        for item in &group.items {
            if let ItemContent::ToolCall { presentation, .. } = &item.content {
                match presentation {
                    ToolPresentation::Read { .. } | ToolPresentation::ImageView { .. } => {
                        reads += 1;
                    }
                    ToolPresentation::Search { .. } => searches += 1,
                    _ => {}
                }
            }
        }
        return match (reads, searches) {
            (r, s) if r > 0 && s > 0 => format!(
                "Read {} {}, searched workspace",
                r,
                if r == 1 { "file" } else { "files" }
            ),
            (r, 0) if r > 0 => format!("Read {} {}", r, if r == 1 { "file" } else { "files" }),
            (0, s) if s > 0 => format!(
                "Searched workspace ({s} {})",
                if s == 1 { "query" } else { "queries" }
            ),
            _ => group.family.group_label(group.items.len()),
        };
    }
    group.family.group_label(group.items.len())
}

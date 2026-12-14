//! Collapsible timed Thought (`Brain` + `Thinking/Thought for Xs`) and unified tool Rollup blocks.

use std::collections::HashMap;

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, prelude::*, px,
};
use gpui_component::text::TextView;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_domain::harness::HarnessBrand;
use sage_ui_model::ToolRollupView;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::ChatPane;
use super::cards::{ToolGroupRenderCtx, render_tool_group};
use super::display_prefs::{default_thought_expanded, resolve_disclosure, toggle_disclosure};
use super::format::{ToolFamily, ToolRunGroup, format_work_duration, group_tool_runs};
use super::shimmer::render_shimmer_text;
use crate::theme::SagePalette;

pub(super) struct ThoughtRenderProps<'a> {
    pub item: &'a ItemProjection,
    pub summary: &'a str,
    pub live: bool,
    pub shimmer_phase: f32,
    pub prefs: TranscriptDisplayPrefs,
}

pub(super) fn render_thought(
    pane_ref: &ChatPane,
    props: &ThoughtRenderProps<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> AnyElement {
    let ThoughtRenderProps {
        item,
        summary,
        live,
        shimmer_phase,
        prefs,
    } = *props;
    let key = format!("{}-t-{}", pane_ref.slot.tag(), item.id.as_str());
    let default_open = default_thought_expanded(prefs);
    let open = resolve_disclosure(&pane_ref.thought_overrides, &key, default_open);
    let end = if live {
        sage_core::time::now_millis()
    } else {
        item.terminal_at.unwrap_or(item.updated_at)
    };
    let label = match (live, format_work_duration(item.created_at, end)) {
        (true, Some(d)) => format!("Thinking for {d}"),
        (true, None) => "Thinking…".to_owned(),
        (false, Some(d)) => format!("Thought for {d}"),
        (false, None) => "Thought".to_owned(),
    };
    let header = disclosure_header(
        DisclosureProps {
            key,
            icon: Some(AssetIcon::Brain),
            label: label.into(),
            open,
            live,
            shimmer_phase,
            palette,
        },
        pane.clone(),
        move |this, k| {
            toggle_disclosure(&mut this.thought_overrides, k, default_open);
        },
    );
    let normalized_summary = normalize_thought_summary(summary);
    let preview_line = live
        .then(|| {
            normalized_summary
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().to_owned())
        })
        .flatten();
    let md_id = SharedString::from(format!(
        "thought-md-{}-{}",
        pane_ref.slot.tag(),
        item.id.as_str()
    ));
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(4.0))
        .child(header)
        .when(open && !normalized_summary.is_empty(), |d| {
            d.child(
                h_flex().w_full().min_w_0().pl(px(10.5)).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .pl(px(13.5))
                        .border_l_1()
                        .border_color(palette.hairline_strong)
                        .text_size(px(12.5))
                        .line_height(px(18.5))
                        .text_color(palette.text_muted)
                        .child(TextView::markdown(md_id, normalized_summary).selectable(true)),
                ),
            )
        })
        .when(!open, |d| {
            d.when_some(preview_line, |d, line| {
                let glow = if palette.is_dark {
                    hsla(0.0, 0.0, 0.96, 1.0)
                } else {
                    palette.accent
                };
                d.child(
                    div()
                        .ml(px(25.0))
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_dim)
                        .child(render_shimmer_text(
                            &line,
                            true,
                            shimmer_phase,
                            palette.text_dim,
                            glow,
                        )),
                )
            })
        })
        .into_any_element()
}

pub(super) struct RollupRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub shimmer_phase: f32,
    pub transcript_display: TranscriptDisplayPrefs,
    pub turn_items: &'a [ItemProjection],
}

pub(super) fn render_rollup(
    pane_ref: &ChatPane,
    key: &str,
    rollup: &ToolRollupView,
    by_id: &HashMap<&str, (usize, &ItemProjection)>,
    ctx: &RollupRenderCtx<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> AnyElement {
    let items: Vec<&ItemProjection> = rollup
        .item_ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).map(|&(_, item)| item))
        .collect();
    let groups = group_tool_runs(&items);
    let mut stack = v_flex().gap(px(3.0));
    let grp_ctx = ToolGroupRenderCtx {
        chat_id: ctx.chat_id,
        harness_brand: ctx.harness_brand,
        live: rollup.live,
        shimmer_phase: ctx.shimmer_phase,
        transcript_display: ctx.transcript_display,
        turn_items: ctx.turn_items,
    };
    for (gidx, grp) in groups.iter().enumerate() {
        stack = stack.child(render_tool_group(
            pane_ref,
            format!("{key}-g{gidx}"),
            grp,
            &grp_ctx,
            pane,
            palette,
        ));
    }
    stack.into_any_element()
}

struct DisclosureProps<'a> {
    key: String,
    icon: Option<AssetIcon>,
    label: SharedString,
    open: bool,
    live: bool,
    shimmer_phase: f32,
    palette: &'a SagePalette,
}

fn disclosure_header(
    props: DisclosureProps<'_>,
    ent: Entity<ChatPane>,
    toggle: impl Fn(&mut ChatPane, &str) + 'static,
) -> AnyElement {
    let DisclosureProps {
        key,
        icon,
        label,
        open,
        live,
        shimmer_phase,
        palette,
    } = props;
    let tkey = key.clone();
    let hover = palette.row_hover;
    let chev = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let glow = if palette.is_dark {
        hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    };
    h_flex()
        .id(SharedString::from(key))
        .h(px(26.0))
        .px(px(4.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| {
            ent.update(cx, |this, cx| {
                toggle(this, &tkey);
                cx.notify();
            });
        })
        .when(live, |d| {
            d.child(div().size(px(6.0)).rounded_full().bg(palette.accent))
        })
        .when_some(icon, |d, ic| {
            d.child(Icon::new(ic).size(px(14.0)).text_color(if live {
                palette.accent
            } else {
                palette.text_muted
            }))
        })
        .child(
            div()
                .text_size(px(12.5))
                .text_color(palette.text_muted)
                .child(render_shimmer_text(
                    label.as_ref(),
                    live,
                    shimmer_phase,
                    palette.text_muted,
                    glow,
                )),
        )
        .child(Icon::new(chev).size(px(11.0)).text_color(palette.text_dim))
        .into_any_element()
}

fn normalize_thought_summary(raw: &str) -> String {
    let mut out = Vec::new();
    let mut prev_blank = false;
    for line in raw.trim().lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            if !prev_blank {
                out.push("");
                prev_blank = true;
            }
        } else {
            out.push(trimmed);
            prev_blank = false;
        }
    }
    out.join("\n")
}

pub(super) fn family_icon(family: ToolFamily) -> AssetIcon {
    match family {
        ToolFamily::Shell => AssetIcon::Terminal,
        ToolFamily::Explored => AssetIcon::Eye,
        ToolFamily::Edited => AssetIcon::FileDiff,
        ToolFamily::Web => AssetIcon::Globe,
        ToolFamily::Mcp => AssetIcon::Plug,
        ToolFamily::Other => AssetIcon::Wrench,
        ToolFamily::Subagents => AssetIcon::Bot,
    }
}

pub(super) fn group_summary_label(group: &ToolRunGroup<'_>, live: bool) -> String {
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
                    ToolPresentation::Read { .. }
                    | ToolPresentation::List { .. }
                    | ToolPresentation::ImageView { .. } => {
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

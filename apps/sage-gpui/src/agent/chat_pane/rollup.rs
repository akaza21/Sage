//! Collapsible timed Thought (`Brain` + `Thinking/Thought for Xs`) and unified tool Rollup blocks.
//! A Thought with an empty or redacted summary renders as a static row with no disclosure.

use std::collections::HashMap;

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, prelude::*, px,
};
use gpui_component::text::TextView;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::ItemProjection;
use sage_domain::harness::HarnessBrand;
use sage_ui_model::ToolRollupView;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::ChatPane;
use super::artifact_card::{ArtifactCardRenderCtx, is_hoisted_artifact_card_item};
use super::display_prefs::{default_thought_expanded, resolve_disclosure, toggle_disclosure};
use super::format::{format_work_duration, group_tool_runs, turn_work_bounds};
use super::shimmer::render_shimmer_text;
use super::subagent_group::is_grouped_subagent_item;
use super::tool_groups::{ToolGroupRenderCtx, render_tool_group};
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
    let fallback_end = if live {
        sage_core::time::now_millis()
    } else {
        item.updated_at
    };
    let (start, end) = turn_work_bounds(item.created_at, item.terminal_at, fallback_end);
    let label = match (live, format_work_duration(start, end)) {
        (true, Some(d)) => format!("Thinking for {d}"),
        (true, None) => "Thinking…".to_owned(),
        (false, Some(d)) => format!("Thought for {d}"),
        (false, None) => "Thought".to_owned(),
    };
    let normalized_summary = normalize_thought_summary(summary);
    let expandable = !normalized_summary.is_empty();
    let header = disclosure_header(
        DisclosureProps {
            key,
            icon: Some(AssetIcon::Brain),
            label: label.into(),
            open,
            expandable,
            live,
            shimmer_phase,
            palette,
        },
        pane.clone(),
        move |this, k| {
            toggle_disclosure(&mut this.thought_overrides, k, default_open);
        },
    );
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
        .when(open && expandable, |d| {
            let body_selector = format!("{md_id}-body");
            d.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .pl(px(10.5))
                    .debug_selector(move || body_selector)
                    .child(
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
    pub artifact_ctx: &'a ArtifactCardRenderCtx<'a>,
    pub exclude_hoisted_artifacts: bool,
    pub exclude_subagents: bool,
}

pub(super) fn render_rollup(
    pane_ref: &ChatPane,
    key: &str,
    rollup: &ToolRollupView,
    by_id: &HashMap<&str, (usize, &ItemProjection)>,
    ctx: &RollupRenderCtx<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> Option<AnyElement> {
    let items: Vec<&ItemProjection> = rollup
        .item_ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).map(|&(_, item)| item))
        .filter(|item| !(ctx.exclude_hoisted_artifacts && is_hoisted_artifact_card_item(item)))
        .filter(|item| !(ctx.exclude_subagents && is_grouped_subagent_item(item)))
        .collect();
    if items.is_empty() {
        return None;
    }
    let groups = group_tool_runs(&items);
    let mut stack = v_flex().gap(px(3.0));
    let grp_ctx = ToolGroupRenderCtx {
        chat_id: ctx.chat_id,
        harness_brand: ctx.harness_brand,
        live: rollup.live,
        shimmer_phase: ctx.shimmer_phase,
        transcript_display: ctx.transcript_display,
        turn_items: ctx.turn_items,
        artifact_ctx: ctx.artifact_ctx,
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
    Some(stack.into_any_element())
}

struct DisclosureProps<'a> {
    key: String,
    icon: Option<AssetIcon>,
    label: SharedString,
    open: bool,
    /// `false` renders a static row: no chevron, hover, or click target.
    expandable: bool,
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
        expandable,
        live,
        shimmer_phase,
        palette,
    } = props;
    let (tkey, chev_selector) = (key.clone(), format!("{key}-chevron"));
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
        .id(SharedString::from(key.clone()))
        .debug_selector(move || key.clone())
        .h(px(26.0))
        .px(px(4.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .when(expandable, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    ent.update(cx, |this, cx| {
                        toggle(this, &tkey);
                        cx.notify();
                    });
                })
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
        .when(expandable, |d| {
            d.child(
                div()
                    .debug_selector(move || chev_selector)
                    .child(Icon::new(chev).size(px(11.0)).text_color(palette.text_dim)),
            )
        })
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

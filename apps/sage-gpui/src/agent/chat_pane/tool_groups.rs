//! Collapsible grouped tool-run disclosure rows extracted from `cards.rs` (`T5`).

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_store::{ItemContent, ItemProjection, SubagentPresentationOrigin, ToolPresentation};
use sage_domain::harness::HarnessBrand;
use sage_ui_model::{HarnessMark, SubagentIdentity, SubagentOrigin};
use sage_workbench_store::TranscriptDisplayPrefs;

use super::ChatPane;
use super::cards::{ToolItemProps, render_tool_item};
use super::display_prefs::{
    default_tool_expanded, default_tool_group_expanded, family_icon, group_summary_label,
    is_tool_live, resolve_disclosure, toggle_disclosure,
};
use super::format::{ToolFamily, ToolRunGroup};
use super::shimmer::render_shimmer_text;
use super::subagent_row::render_mark_stack;
use crate::theme::SagePalette;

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
                    harness_id: None,
                    presentation,
                    input_summary: input_summary.as_ref().map(|s| s.as_str()),
                    output_summary: output_summary.as_ref().map(|s| s.as_str()),
                    turn_items: ctx.turn_items,
                    subagent_ctx: &pane_ref.subagent_ctx,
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
    let header_live = group_live && !open;
    let label = group_summary_label(group, group_live);
    let hover = palette.row_hover;
    let (toggle_pane, toggle_key) = (pane.clone(), group_key.clone());
    let glow = if palette.is_dark {
        hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    };
    let label_base = if header_live {
        palette.text_muted
    } else {
        palette.text_secondary
    };
    let icon_color = if header_live {
        palette.accent
    } else {
        palette.text_muted
    };
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };

    let leading_mark: AnyElement = if group.family == ToolFamily::Subagents {
        let marks = collect_group_subagent_marks(pane_ref, ctx.harness_brand, &group.items);
        render_mark_stack(&marks, 14.0, palette)
    } else if let Some(icon) = family_icon(group.family) {
        Icon::new(icon)
            .size(px(14.0))
            .text_color(icon_color)
            .into_any_element()
    } else {
        div().into_any_element()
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
            .child(leading_mark)
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(label_base)
                    .child(render_shimmer_text(
                        &label,
                        header_live,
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

fn collect_group_subagent_marks(
    pane_ref: &ChatPane,
    fallback_brand: Option<HarnessBrand>,
    items: &[&ItemProjection],
) -> Vec<HarnessMark> {
    let mut marks = Vec::new();
    for item in items {
        let identity: SubagentIdentity = match &item.content {
            ItemContent::ToolCall {
                presentation:
                    ToolPresentation::Subagent {
                        activity_id,
                        origin: SubagentPresentationOrigin::SageRun,
                        ..
                    },
                ..
            } => activity_id
                .as_ref()
                .and_then(|aid| pane_ref.subagent_ctx.find_delegated(aid.as_str()))
                .map(|view| pane_ref.subagent_ctx.resolve_sagerun(view))
                .unwrap_or_else(|| SubagentIdentity {
                    harness_id: None,
                    mark: HarnessMark::from_harness(fallback_brand, "Agent", None),
                    harness_display_name: "Agent".to_owned(),
                    model_id: None,
                    model_display_name: None,
                    effort: None,
                    source: sage_ui_model::IdentitySource::Requested,
                    origin: SubagentOrigin::SageRun,
                }),
            _ => {
                let mut resolved = pane_ref.subagent_ctx.resolve_native(
                    item.session_id.as_str(),
                    None,
                    None,
                    None,
                );
                if matches!(resolved.mark, HarnessMark::Monogram { .. })
                    && let Some(brand) = fallback_brand
                {
                    resolved.mark = HarnessMark::Brand(brand);
                }
                resolved
            }
        };
        marks.push(identity.mark);
    }
    marks
}

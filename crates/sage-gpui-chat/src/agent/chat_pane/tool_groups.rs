//! The foldable line of several tool calls of one kind, such as `Read 4 files`.

use gpui::{AnyElement, IntoElement as _, ParentElement as _, Styled as _, div, px};
use gpui_component::{Icon, v_flex};
use sage_acp_store::{ItemContent, ItemProjection, SubagentPresentationOrigin, ToolPresentation};
use sage_ui_model::HarnessMark;

use super::cards::render_tool_item;
use super::display_prefs::{default_tool_group_expanded, is_tool_live};
use super::folds::{flip_from_default, fold_body, fold_header, folds, is_open};
use super::subagent_row::render_mark_stack;
use super::tool_families::{ToolFamily, ToolRunGroup, family_icon, group_summary_label};
use super::turn_ctx::TurnRenderCtx;
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::fold_icon;

pub(super) fn render_tool_group(
    key: String,
    group: &ToolRunGroup<'_>,
    live: bool,
    ctx: &TurnRenderCtx<'_>,
) -> AnyElement {
    if let [item] = group.items[..] {
        return render_tool_item(item, ctx);
    }
    let (pane_ref, palette) = (ctx.pane_ref, ctx.palette);
    let live = live
        || group.items.iter().any(|item| {
            is_tool_live(item.tool_state)
                || pane_ref.subagent_ctx.is_pending_spawn_approval_item(item)
        });
    let opens = default_tool_group_expanded(ctx.transcript_display, live);
    let open = is_open(&pane_ref.tool_group_overrides, &key, opens);
    let label = group_summary_label(group, live);
    let moves = live && !open;
    let (icon_color, label_color) = if moves {
        (palette.accent, palette.text_muted)
    } else {
        (palette.text_muted, palette.text_secondary)
    };
    let mark = if group.family == ToolFamily::Subagents {
        let marks: Vec<_> = (group.items.iter())
            .map(|item| subagent_mark(item, ctx))
            .collect();
        render_mark_stack(&marks, 14.0, palette)
    } else if let Some(icon) = family_icon(group.family) {
        Icon::new(icon)
            .size(px(14.0))
            .text_color(icon_color)
            .into_any_element()
    } else {
        div().into_any_element()
    };
    let header = fold_header(&key)
        .child(mark)
        .child(
            ctx.moving_text(&label, moves, label_color)
                .text_size(ui_px(12.5)),
        )
        .child(fold_icon(open).size(px(11.0)).text_color(palette.text_dim));
    let header = folds(header, key, ctx.pane, palette, move |pane, key| {
        flip_from_default(&mut pane.tool_group_overrides, key, opens);
    });
    let body = open.then(|| {
        let rows = group.items.iter().map(|item| render_tool_item(item, ctx));
        fold_body(v_flex().gap(px(3.0)).children(rows), palette.hairline)
    });
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(2.0))
        .child(header)
        .children(body)
        .into_any_element()
}

fn subagent_mark(item: &ItemProjection, ctx: &TurnRenderCtx<'_>) -> HarnessMark {
    let known = &ctx.pane_ref.subagent_ctx;
    if let ItemContent::ToolCall {
        presentation:
            ToolPresentation::Subagent {
                label,
                activity_id,
                origin: SubagentPresentationOrigin::SageRun,
                ..
            },
        input_summary,
        ..
    } = &item.content
    {
        let child_id = activity_id.as_ref().map(|id| id.as_str());
        let input = input_summary.as_ref().map(|text| text.as_str());
        let identity = known.resolve_sagerun_item_identity(child_id, input, label.as_str());
        return identity.mark;
    }
    let identity = known.resolve_native(item.session_id.as_str(), ctx.harness_id, None, None);
    match (identity.mark, ctx.harness_brand) {
        (HarnessMark::Monogram { .. }, Some(brand)) => HarnessMark::Brand(brand),
        (mark, _) => mark,
    }
}

//! A thought of the agent, with its time and text. One without text cannot be opened.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::ItemProjection;

use super::folds::{flip_from_default, fold_body, fold_header, folds, is_open};
use super::format::work_time;
use super::text_drawing::CardMarkdown;
use super::turn_ctx::TurnRenderCtx;
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::fold_icon;

pub(super) fn render_thought(
    item: &ItemProjection,
    summary: &str,
    live: bool,
    ctx: &TurnRenderCtx<'_>,
) -> AnyElement {
    let (pane_ref, palette) = (ctx.pane_ref, ctx.palette);
    let (slot_tag, item_id) = (pane_ref.slot.tag(), item.id.as_str());
    let key = format!("{slot_tag}-t-{item_id}");
    let opens = ctx.transcript_display.auto_expand_reasoning;
    let open = is_open(&pane_ref.thought_overrides, &key, opens);
    let ended_at = if live {
        sage_core::time::now_millis()
    } else {
        item.updated_at
    };
    let label = match (live, work_time(item.created_at, item.terminal_at, ended_at)) {
        (true, Some(time)) => format!("Thinking for {time}"),
        (true, None) => "Thinking…".to_owned(),
        (false, Some(time)) => format!("Thought for {time}"),
        (false, None) => "Thought".to_owned(),
    };
    let icon_color = if live {
        palette.accent
    } else {
        palette.text_muted
    };
    let mut lines: Vec<_> = summary.trim().lines().map(str::trim_end).collect();
    lines.dedup_by(|line, before| line.is_empty() && before.is_empty());
    let latest_line = lines.last().filter(|_| live && !open).map(|line| {
        ctx.moving_text(line.trim(), true, palette.text_dim)
            .ml(px(25.0))
            .truncate()
            .text_size(ui_px(12.0))
    });
    let text = lines.join("\n");
    let header = fold_header(&key)
        .debug_selector(|| key.clone())
        .child(
            Icon::new(AssetIcon::Brain)
                .size(px(14.0))
                .text_color(icon_color),
        )
        .child(
            ctx.moving_text(&label, live, palette.text_muted)
                .text_size(ui_px(12.5)),
        )
        .when(!text.is_empty(), |header| {
            let chevron = fold_icon(open).size(px(11.0)).text_color(palette.text_dim);
            let selector = format!("{key}-chevron");
            let header = header.child(div().debug_selector(|| selector).child(chevron));
            folds(header, key, ctx.pane, palette, move |pane, key| {
                flip_from_default(&mut pane.thought_overrides, key, opens);
            })
        });
    let body = (open && !text.is_empty()).then(|| {
        let id = format!("thought-md-{slot_tag}-{item_id}");
        let selector = format!("{id}-body");
        let content = v_flex()
            .text_size(ui_px(12.5))
            .line_height(ui_px(18.5))
            .text_color(palette.text_muted)
            .child(CardMarkdown::new(id, text).selectable());
        fold_body(content, palette.hairline_strong).debug_selector(|| selector)
    });
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(4.0))
        .child(header)
        .children(body)
        .children(latest_line)
        .into_any_element()
}

//! The right end of the message box: dictate, queue, send and stop.

use gpui::{
    Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ComposerView;
use super::pill_props::PillProps;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{
    KeyboardStop as _, Labeled as _, Named as _, picks, tinted_icon, toast, words,
};

pub(super) fn round_tool(id: String) -> Stateful<Div> {
    h_flex()
        .named(id)
        .size(px(28.0))
        .flex_shrink_0()
        .rounded_full()
        .items_center()
        .justify_center()
        .cursor_pointer()
}

pub(super) fn render_composer_pill_tail(
    props: &PillProps<'_>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let slot_tag = props.view.slot.tag();
    let (hover, text_primary) = (palette.row_hover, palette.text_primary);
    let (send_ok, active_turn) = (props.send_ok, props.active_turn);
    let dictate = (!props.narrow || !active_turn).then(|| {
        round_tool(format!("comp-mic-{slot_tag}"))
            .text_color(palette.text_muted)
            .hover(move |tool| tool.bg(hover).text_color(text_primary))
            .labeled(props.dictate_label.clone())
            .keyboard_stop(palette)
            .on_click(picks(composer, ComposerView::start_voice_dictation))
            .child(Icon::new(AssetIcon::Mic).size(px(14.5)))
    });
    let reason = props.disabled_reason.clone().filter(|_| !send_ok);
    let queue = props.busy_send_name.map(|name| {
        let word = name.split_once(':').map_or(name, |(word, _)| word);
        let reason = reason.clone();
        h_flex()
            .named(format!("comp-queue-{slot_tag}"))
            .h(px(26.0))
            .px(px(9.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(palette.row_selected)
            .items_center()
            .when(!send_ok, |queue| queue.opacity(0.45))
            .cursor_pointer()
            .hover(move |queue| queue.bg(hover))
            .labeled(name)
            .keyboard_stop(palette)
            .on_click(picks(composer, move |c, window, cx| {
                if send_ok {
                    c.send_or_queue(false, window, cx);
                } else if let Some(reason) = &reason {
                    toast(&c.state, reason.clone(), true, cx);
                }
            }))
            .child(
                words(11.5, text_primary, word)
                    .font_medium()
                    .debug_selector(move || name.to_owned()),
            )
    });
    let last = if active_turn {
        round_tool(format!("comp-stop-{slot_tag}"))
            .button_stop("Stop response", palette)
            .bg(text_primary)
            .on_click(picks(composer, ComposerView::cancel_active_turn))
            .child(tinted_icon(IconName::Square, 11.0, palette.window))
    } else {
        let (fill, arrow) = if send_ok {
            (text_primary, palette.window)
        } else {
            (palette.fill_soft, palette.text_dim)
        };
        let send = picks(composer, |c, window, cx| c.send_or_queue(false, window, cx));
        round_tool(format!("comp-send-{slot_tag}"))
            .button_stop("Send message", palette)
            .bg(fill)
            .when(!send_ok, |tool| tool.cursor_default())
            .when_some(reason, |tool, reason| {
                tool.tooltip(move |window, cx| Tooltip::new(reason.clone()).build(window, cx))
            })
            .on_click(move |click, window, cx| {
                if send_ok && click.click_count() < 2 {
                    send(click, window, cx);
                }
            })
            .child(tinted_icon(IconName::ArrowUp, 16.0, arrow))
    };
    h_flex()
        .gap(px(6.0))
        .items_center()
        .flex_shrink_0()
        .children(dictate)
        .children(queue)
        .child(last)
}

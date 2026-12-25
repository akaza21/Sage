//! Right-hand composer toolbar controls: Mic dictation toggle, Queue follow-up, Send, and Stop.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ComposerView;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, Labeled as _, toast};

pub(super) struct PillTailProps<'a> {
    pub slot_tag: &'a str,
    pub narrow: bool,
    pub active_turn: bool,
    pub has_content: bool,
    pub send_ok: bool,
    pub disabled_reason: Option<String>,
    pub dictate_label: SharedString,
}

pub(super) fn render_composer_pill_tail(
    props: &PillTailProps<'_>,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = props.slot_tag;
    let hover = palette.row_hover;
    let (send_c, queue_c, stop_c, mic_c, reason_st) = (
        composer.clone(),
        composer.clone(),
        composer.clone(),
        composer.clone(),
        state.clone(),
    );
    let send_ok = props.send_ok;
    let disabled_reason = props.disabled_reason.clone();
    let active_turn = props.active_turn;

    h_flex()
        .gap(px(6.0))
        .items_center()
        .flex_shrink_0()
        .when(!props.narrow || !active_turn, |row| {
            let text_primary = palette.text_primary;
            row.child(
                h_flex()
                    .id(SharedString::from(format!("comp-mic-{slot_tag}")))
                    .size(px(28.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(palette.text_muted)
                    .hover(move |d| d.bg(hover).text_color(text_primary))
                    .labeled(props.dictate_label.clone())
                    .keyboard_stop(palette)
                    .on_click(move |_, win, cx| {
                        mic_c.update(cx, |c, cx| c.start_voice_dictation(win, cx));
                    })
                    .child(Icon::new(AssetIcon::Mic).size(px(14.5))),
            )
        })
        .when(active_turn && props.has_content, |d| {
            let reason_clone = disabled_reason.clone();
            let r_st = reason_st.clone();
            d.child(
                h_flex()
                    .id(SharedString::from(format!("comp-queue-{slot_tag}")))
                    .h(px(26.0))
                    .px(px(9.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(palette.row_selected)
                    .items_center()
                    .when(!send_ok, |b| b.opacity(0.45))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .button_stop("Queue message", palette)
                    .on_click(move |_, win, cx| {
                        if send_ok {
                            queue_c.update(cx, |c, cx| c.send_or_queue(false, win, cx));
                        } else if let Some(reason) = reason_clone.as_deref() {
                            let msg = reason.to_owned();
                            toast(&r_st, msg, true, cx);
                        }
                    })
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .child("Queue"),
                    ),
            )
        })
        .when(!active_turn, |d| {
            let send_reason = (!send_ok).then(|| disabled_reason.clone()).flatten();
            d.child(
                h_flex()
                    .id(SharedString::from(format!("comp-send-{slot_tag}")))
                    .button_stop("Send message", palette)
                    .size(px(28.0))
                    .rounded_full()
                    .bg(if send_ok {
                        palette.text_primary
                    } else {
                        palette.fill_soft
                    })
                    .items_center()
                    .justify_center()
                    .when(send_ok, |b| b.cursor_pointer())
                    .when_some(send_reason, |b, reason| {
                        b.tooltip(move |window, cx| Tooltip::new(reason.clone()).build(window, cx))
                    })
                    .on_click(move |click, win, cx| {
                        if send_ok && click.click_count() < 2 {
                            send_c.update(cx, |c, cx| c.send_or_queue(false, win, cx));
                        }
                    })
                    .child(
                        Icon::new(IconName::ArrowUp)
                            .size(px(16.0))
                            .text_color(if send_ok {
                                palette.window
                            } else {
                                palette.text_dim
                            }),
                    ),
            )
        })
        .when(active_turn, |d| {
            d.child(
                h_flex()
                    .id(SharedString::from(format!("comp-stop-{slot_tag}")))
                    .button_stop("Stop response", palette)
                    .size(px(28.0))
                    .rounded_full()
                    .bg(palette.text_primary)
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        stop_c.update(cx, |c, cx| c.cancel_active_turn(cx));
                    })
                    .child(
                        Icon::new(IconName::Square)
                            .size(px(11.0))
                            .text_color(palette.window),
                    ),
            )
        })
        .into_any_element()
}

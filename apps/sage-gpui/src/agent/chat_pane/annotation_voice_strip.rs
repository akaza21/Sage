//! Calm neutral live voice dictation strip (`×` cancel | scrolling neutral dot-to-bar waveform |
//! `■` stop & keep) rendered inside the Annotation Composer while `VoiceTarget::Annotation` is active.

use gpui::{
    AnyElement, App, ClickEvent, Entity, FontWeight, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex, v_flex};

use crate::agent::composer::render_scrolling_waveform;
use crate::state::{AnnotationVoiceSnapshot, WorkbenchState};
use crate::theme::SagePalette;

/// Compact neutral scrolling-waveform strip rendered inside the Annotation Composer while
/// `VoiceTarget::Annotation` is active.
pub fn render_annotation_voice_strip(
    target_id: &str,
    snap: &AnnotationVoiceSnapshot,
    state: &Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let interim = snap.interim_text.trim();
    let (cancel_st, done_st) = (state.clone(), state.clone());
    let row_selected = p.row_selected;
    let fill_active = p.fill_active;

    v_flex()
        .id(SharedString::from(format!("ann-voice-strip-{target_id}")))
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .gap(px(6.0))
        .rounded(px(10.0))
        .bg(p.composer)
        .border_1()
        .border_color(p.hairline_strong)
        .when(!interim.is_empty(), |col| {
            col.child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(2.0))
                    .whitespace_normal()
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(p.accent)
                    .child(interim.to_owned()),
            )
        })
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .id(SharedString::from(format!("ann-voice-cancel-{target_id}")))
                        .size(px(26.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(p.row_hover)
                        .border_1()
                        .border_color(p.hairline_strong)
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(row_selected))
                        .tooltip(|window, cx| Tooltip::new("Cancel dictation").build(window, cx))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cancel_st.update(cx, |s, cx| s.cancel_annotation_voice_dictation(cx));
                        })
                        .child(
                            Icon::new(IconName::Close)
                                .size(px(12.0))
                                .text_color(p.text_primary),
                        ),
                )
                .child(render_scrolling_waveform(&snap.waveform_samples, 16.0, p))
                .child(
                    h_flex()
                        .id(SharedString::from(format!("ann-voice-done-{target_id}")))
                        .size(px(26.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(p.row_selected)
                        .border_1()
                        .border_color(p.hairline_strong)
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(fill_active))
                        .tooltip(|window, cx| Tooltip::new("Stop & keep text").build(window, cx))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            done_st.update(cx, |s, cx| s.stop_annotation_voice_dictation(cx));
                        })
                        .child(div().size(px(8.5)).rounded(px(2.0)).bg(p.text_primary)),
                ),
        )
        .into_any_element()
}

/// Shared compact rounded-full pill button for Annotation Composer voice controls.
pub(super) fn voice_pill_button(
    id: String,
    height: f32,
    bg: Hsla,
    fg: Hsla,
    icon: Option<(IconName, f32, Hsla)>,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .id(SharedString::from(id))
        .h(px(height))
        .px(px(8.0))
        .gap(px(4.0))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .items_center()
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .on_click(on_click)
        .when_some(icon, |row, (ic, sz, col)| {
            row.child(Icon::new(ic).size(px(sz)).text_color(col))
        })
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .child(label),
        )
        .into_any_element()
}

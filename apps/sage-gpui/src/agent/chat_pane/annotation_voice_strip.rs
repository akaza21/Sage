//! Compact live voice recording strip (`pulsing red dot + 12-bar RMS waveform + M:SS + interim
//! spoken text + Cancel / Done`) rendered inside the Annotation Composer.

use gpui::{
    AnyElement, App, ClickEvent, Entity, FontWeight, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};

use super::{annotation_waveform_heights, format_elapsed_mm_ss};
use crate::state::{AnnotationVoiceSnapshot, WorkbenchState};
use crate::theme::SagePalette;

/// Compact live recording strip rendered inside the Annotation Composer while
/// `VoiceTarget::Annotation` is active.
pub fn render_annotation_voice_strip(
    target_id: &str,
    snap: &AnnotationVoiceSnapshot,
    state: &Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let now_ms = sage_core::time::now_millis();
    let pulse =
        0.5 + 0.5 * ((now_ms.rem_euclid(1_200) as f32 / 1_200.0) * std::f32::consts::TAU).sin();
    let halo_alpha = (0.18 + 0.24 * pulse + snap.rms.min(0.4) * 0.4).min(0.55);
    let heights = annotation_waveform_heights(&snap.level_bars, snap.speaking, now_ms);
    let interim = snap.interim_text.trim();
    let (cancel_st, done_st) = (state.clone(), state.clone());

    let mut bars = h_flex().items_center().gap(px(2.0)).h(px(14.0));
    for (idx, h) in heights.into_iter().enumerate() {
        let color = if snap.level_bars[idx] > 0.08 || snap.speaking {
            p.danger
        } else {
            p.danger.opacity(0.42)
        };
        bars = bars.child(div().w(px(2.0)).h(px(h)).rounded_full().bg(color));
    }

    let cancel_pill = voice_pill_button(
        format!("ann-voice-cancel-{target_id}"),
        22.0,
        p.fill_soft,
        p.text_secondary,
        None,
        "Cancel",
        move |_, _, cx| {
            cx.stop_propagation();
            cancel_st.update(cx, |s, cx| s.cancel_annotation_voice_dictation(cx));
        },
    );
    let done_pill = voice_pill_button(
        format!("ann-voice-done-{target_id}"),
        22.0,
        p.danger,
        p.text_inverse,
        Some((IconName::Square, 8.0, p.text_inverse)),
        "Done",
        move |_, _, cx| {
            cx.stop_propagation();
            done_st.update(cx, |s, cx| s.stop_annotation_voice_dictation(cx));
        },
    );
    let dot = h_flex()
        .size(px(14.0))
        .rounded_full()
        .bg(p.danger.opacity(halo_alpha))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(div().size(px(7.0)).rounded_full().bg(p.danger));

    v_flex()
        .id(SharedString::from(format!("ann-voice-strip-{target_id}")))
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .gap(px(5.0))
        .rounded(px(8.0))
        .bg(p.danger_surface.opacity(0.75))
        .border_1()
        .border_color(p.danger.opacity(0.35))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(6.0))
                .child(dot)
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child(format_elapsed_mm_ss(snap.elapsed_secs)),
                )
                .child(bars)
                .child(div().flex_1())
                .child(cancel_pill)
                .child(done_pill),
        )
        .when(!interim.is_empty(), |col| {
            col.child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .text_color(p.text_secondary)
                    .child(format!("“{interim}”")),
            )
        })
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

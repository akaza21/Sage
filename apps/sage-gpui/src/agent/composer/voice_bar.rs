//! Calm inline live voice dictation UI for the Composer pill:
//! - Word-by-word inline live transcript: confirmed text in `text_primary`, ONLY the active
//!   1–2 unstable words in crisp sky-blue (`#60A5FA` dark / `#2563EB` light) + live blinking caret
//! - Full-width 30 fps scrolling waveform (`×` cancel | 96-sample dot-to-bar | `■` keep | `↑` send)

#[path = "voice_waveform.rs"]
mod waveform;

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, h_flex};

pub(crate) use self::waveform::{
    dictated_words, redraw_while_dictating, render_scrolling_waveform, round_button,
};
pub use self::waveform::{split_voice_display_segments, voice_active_word_color};
use super::ComposerView;
use crate::state::VoiceLiveMetrics;
use crate::theme::SagePalette;

pub(super) struct VoiceBarProps<'a> {
    pub slot_tag: &'a str,
    pub metrics: VoiceLiveMetrics,
    pub draft_text: &'a str,
    pub partial_text: &'a str,
    pub stable_partial_text: &'a str,
    pub unstable_tail_text: &'a str,
    pub has_content: bool,
}

fn caret_opacity(metrics: &VoiceLiveMetrics) -> f32 {
    if metrics.stopping {
        return 0.35;
    }
    if metrics.speaking {
        return 0.92;
    }
    if (metrics.elapsed_ms / 530).is_multiple_of(2) {
        0.88
    } else {
        0.16
    }
}

/// Renders the inline live transcript at the top of the Composer pill while dictating:
/// confirmed words in crisp `text_primary`, ONLY the last 1–2 active words in sky-blue,
/// followed by a crisp inline vertical typing caret `|`.
pub(super) fn render_voice_transcript_area(
    props: &VoiceBarProps<'_>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = props.slot_tag;
    let words = split_voice_display_segments(
        props.draft_text,
        props.stable_partial_text,
        props.unstable_tail_text,
        props.partial_text,
    );
    let active_blue = voice_active_word_color(palette);
    let caret = caret_opacity(&props.metrics);

    let body = div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .text_size(px(13.5))
        .line_height(px(21.0));

    let content = if words.0.is_empty() && words.1.is_empty() {
        let pulse_phase = ((props.metrics.elapsed_ms / 240) % 4) as f32;
        let dot_opacity = 0.45 + 0.55 * (1.0 - ((pulse_phase - 1.5).abs() / 1.5));
        let status_label = if props.metrics.stopping {
            "Finishing…"
        } else if !props.metrics.model_loaded && props.metrics.elapsed_ms > 450 {
            "Listening (warming voice model)…"
        } else {
            "Listening…"
        };
        h_flex()
            .gap(px(8.0))
            .items_center()
            .child(div().size(px(7.0)).rounded_full().bg(active_blue.opacity(
                if props.metrics.speaking {
                    1.0
                } else {
                    dot_opacity
                },
            )))
            .child(
                div()
                    .text_size(px(13.5))
                    .line_height(px(21.0))
                    .text_color(palette.text_placeholder)
                    .child(status_label),
            )
            .into_any_element()
    } else {
        body.text_color(palette.text_primary)
            .child(dictated_words(words, caret, palette))
            .into_any_element()
    };

    div()
        .id(SharedString::from(format!(
            "comp-voice-transcript-{slot_tag}"
        )))
        .w_full()
        .min_w_0()
        .px(px(16.0))
        .pt(px(14.0))
        .pb(px(8.0))
        .min_h(px(44.0))
        .max_h(px(176.0))
        .overflow_y_scroll()
        .child(content)
        .into_any_element()
}

/// Renders the bottom dictation bar replacing the composer toolbar while dictating:
/// `[×]` cancel | full-width 30 fps live waveform | `[■]` stop & keep | `[↑]` stop & send.
pub(super) fn render_voice_dictation_footer(
    props: &VoiceBarProps<'_>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = props.slot_tag;
    let (cancel_c, stop_c, send_c) = (composer.clone(), composer.clone(), composer.clone());
    let stopping = props.metrics.stopping;
    let send_enabled = !stopping
        && (props.has_content
            || !props.draft_text.trim().is_empty()
            || !props.partial_text.trim().is_empty());
    let active_blue = voice_active_word_color(palette);
    let stop_border = if props.metrics.speaking && !stopping {
        active_blue.opacity(0.65)
    } else if !props.metrics.model_loaded && !stopping {
        active_blue.opacity(0.35)
    } else {
        palette.hairline_strong
    };
    let row_selected = palette.row_selected;
    let fill_active = palette.fill_active;

    h_flex()
        .id(SharedString::from(format!("comp-voice-bar-{slot_tag}")))
        .w_full()
        .h(px(48.0))
        .px(px(12.0))
        .pb(px(4.0))
        .gap(px(10.0))
        .items_center()
        .child(
            round_button(
                format!("comp-voice-cancel-{slot_tag}"),
                32.0,
                "Cancel dictation",
            )
            .bg(palette.row_hover)
            .border_1()
            .border_color(palette.hairline_strong)
            .cursor_pointer()
            .hover(move |s| s.bg(row_selected))
            .on_click(move |_, win, cx| {
                cancel_c.update(cx, |c, cx| c.cancel_voice_dictation(win, cx));
            })
            .child(
                Icon::new(IconName::Close)
                    .size(px(14.0))
                    .text_color(palette.text_primary),
            ),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .px(px(4.0))
                .items_center()
                .child(render_scrolling_waveform(
                    &props.metrics.waveform_samples,
                    26.0,
                    palette,
                )),
        )
        .child(
            h_flex()
                .gap(px(8.0))
                .items_center()
                .flex_shrink_0()
                .child(
                    round_button(
                        format!("comp-voice-stop-{slot_tag}"),
                        32.0,
                        "Stop & keep text",
                    )
                    .bg(palette.row_selected)
                    .border_1()
                    .border_color(stop_border)
                    .when(stopping, |b| b.opacity(0.55))
                    .when(!stopping, |b| {
                        b.cursor_pointer().hover(move |s| s.bg(fill_active))
                    })
                    .on_click(move |_, win, cx| {
                        if !stopping {
                            stop_c.update(cx, |c, cx| c.stop_voice_and_keep(win, cx));
                        }
                    })
                    .child(
                        div()
                            .size(px(10.0))
                            .rounded(px(2.5))
                            .bg(palette.text_primary),
                    ),
                )
                .child(
                    round_button(format!("comp-voice-send-{slot_tag}"), 32.0, "Stop & send")
                        .bg(if send_enabled {
                            palette.text_primary
                        } else {
                            palette.text_primary.opacity(0.32)
                        })
                        .when(send_enabled, |b| {
                            b.cursor_pointer().hover(|s| s.opacity(0.9))
                        })
                        .on_click(move |_, win, cx| {
                            if send_enabled {
                                send_c.update(cx, |c, cx| c.stop_voice_and_send(win, cx));
                            }
                        })
                        .child(Icon::new(IconName::ArrowUp).size(px(16.0)).text_color(
                            if send_enabled {
                                palette.window
                            } else {
                                palette.window.opacity(0.6)
                            },
                        )),
                ),
        )
        .into_any_element()
}

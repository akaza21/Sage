//! Calm inline live voice dictation UI for the Composer pill:
//! - Word-by-word inline live transcript: confirmed text in `text_primary`, ONLY the active
//!   1–2 unstable words in crisp sky-blue (`#60A5FA` dark / `#2563EB` light) + live blinking caret
//! - Full-width 30 fps scrolling waveform (`×` cancel | 96-sample dot-to-bar | `■` keep | `↑` send)

#[path = "voice_waveform.rs"]
mod waveform;

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, HighlightStyle, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex};

pub(crate) use self::waveform::render_scrolling_waveform;
pub use self::waveform::{split_voice_display_segments, voice_active_word_color};
use super::ComposerView;
use crate::agent::resolve_slot_chat_id;
use crate::state::{DRAFT_CHAT_KEY, VoiceLiveMetrics};
use crate::theme::SagePalette;

const WAVEFORM_TICK_MS: u64 = 33;

/// Runs a smooth 33 ms (~30 fps) redraw timer ONLY while this composer slot is actively dictating.
pub(super) fn sync_voice_meter_timer(
    composer: &mut ComposerView,
    dictating: bool,
    cx: &mut Context<ComposerView>,
) {
    if dictating {
        if composer.voice_meter_task.is_none() {
            composer.voice_meter_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(WAVEFORM_TICK_MS))
                        .await;
                    let keep = this
                        .update(cx, |comp, cx| {
                            let s = comp.state.read(cx);
                            let key = resolve_slot_chat_id(s, comp.slot)
                                .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
                            let active =
                                s.voice_state.dictating_chat_id.as_deref() == Some(key.as_str());
                            if active {
                                cx.notify();
                            } else {
                                comp.voice_meter_task = None;
                            }
                            active
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            }));
        }
    } else {
        composer.voice_meter_task = None;
    }
}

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
    let (confirmed, active_tail) = split_voice_display_segments(
        props.draft_text,
        props.stable_partial_text,
        props.unstable_tail_text,
        props.partial_text,
    );
    let active_blue = voice_active_word_color(palette);
    let caret_color = palette.text_primary.opacity(caret_opacity(&props.metrics));

    let body = div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .text_size(px(13.5))
        .line_height(px(21.0));

    let content = if confirmed.is_empty() && active_tail.is_empty() {
        let pulse_phase = ((props.metrics.elapsed_ms / 240) % 4) as f32;
        let dot_opacity = 0.45 + 0.55 * (1.0 - ((pulse_phase - 1.5).abs() / 1.5));
        let status_label = if props.metrics.stopping {
            "Finishing..."
        } else if !props.metrics.model_loaded && props.metrics.elapsed_ms > 450 {
            "Listening (warming voice model)..."
        } else {
            "Listening..."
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
        let mut text = String::new();
        let mut highlights = Vec::new();
        if !confirmed.is_empty() {
            text.push_str(&confirmed);
        }
        if !active_tail.is_empty() {
            if !text.is_empty() {
                text.push(' ');
            }
            let tail_start = text.len();
            text.push_str(&active_tail);
            let tail_end = text.len();
            highlights.push((
                tail_start..tail_end,
                HighlightStyle {
                    color: Some(active_blue),
                    ..Default::default()
                },
            ));
        }
        text.push('\u{200A}');
        let caret_start = text.len();
        text.push('|');
        let caret_end = text.len();
        highlights.push((
            caret_start..caret_end,
            HighlightStyle {
                color: Some(caret_color),
                ..Default::default()
            },
        ));
        body.text_color(palette.text_primary)
            .child(StyledText::new(text).with_highlights(highlights))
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
            h_flex()
                .id(SharedString::from(format!("comp-voice-cancel-{slot_tag}")))
                .size(px(32.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(palette.row_hover)
                .border_1()
                .border_color(palette.hairline_strong)
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(row_selected))
                .tooltip(|window, cx| Tooltip::new("Cancel dictation").build(window, cx))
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
                    h_flex()
                        .id(SharedString::from(format!("comp-voice-stop-{slot_tag}")))
                        .size(px(32.0))
                        .rounded_full()
                        .bg(palette.row_selected)
                        .border_1()
                        .border_color(stop_border)
                        .items_center()
                        .justify_center()
                        .when(stopping, |b| b.opacity(0.55))
                        .when(!stopping, |b| {
                            b.cursor_pointer().hover(move |s| s.bg(fill_active))
                        })
                        .tooltip(|window, cx| Tooltip::new("Stop & keep text").build(window, cx))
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
                    h_flex()
                        .id(SharedString::from(format!("comp-voice-send-{slot_tag}")))
                        .size(px(32.0))
                        .rounded_full()
                        .bg(if send_enabled {
                            palette.text_primary
                        } else {
                            palette.text_primary.opacity(0.32)
                        })
                        .items_center()
                        .justify_center()
                        .when(send_enabled, |b| {
                            b.cursor_pointer().hover(|s| s.opacity(0.9))
                        })
                        .tooltip(|window, cx| Tooltip::new("Stop & send").build(window, cx))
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

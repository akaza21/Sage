//! Calm inline live voice dictation UI for the Composer pill:
//! - Inline wrapping live transcript (finalized text in `text_primary` + live interim tail in `accent`)
//! - Full-width scrolling live audio waveform (`×` cancel | 96-sample dot-to-bar waveform | `■` keep | `↑` send)

use std::time::Duration;

use gpui::{
    AnyElement, Bounds, Context, Corners, Entity, HighlightStyle, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledText, canvas, div, fill, point, prelude::FluentBuilder as _, px, size,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex};

use super::ComposerView;
use crate::agent::resolve_slot_chat_id;
use crate::state::{DRAFT_CHAT_KEY, VoiceLiveMetrics};
use crate::theme::SagePalette;

const SILENCE_FLOOR: f32 = 0.04;
const MAX_VISIBLE_BARS: usize = 96;

/// Maps a normalized `[0.0, 1.0]` waveform sample to a centered bar height in pixels.
/// Silence (`< 0.04`) renders as a crisp `2px` dot; speech scales smoothly up to `max_height`.
pub(crate) fn waveform_bar_height(sample: f32, max_height: f32) -> f32 {
    if !sample.is_finite() || sample < SILENCE_FLOOR {
        2.0
    } else {
        (2.0 + sample.clamp(0.0, 1.0) * (max_height - 2.0)).clamp(3.0, max_height)
    }
}

/// Renders a full-width scrolling neutral dot-to-bar waveform that adapts cleanly to container width.
pub(crate) fn render_scrolling_waveform(
    samples: &[f32],
    max_height: f32,
    palette: &SagePalette,
) -> AnyElement {
    let data: Vec<f32> = samples.to_vec();
    let dot_color = palette.text_dim;
    let soft_bar = palette.text_muted;
    let strong_bar = palette.text_secondary;

    div()
        .flex_1()
        .min_w_0()
        .h(px(max_height + 4.0))
        .overflow_hidden()
        .child(
            canvas(
                |bounds, _, _| bounds,
                move |bounds: Bounds<Pixels>, _, window, _| {
                    let width = f32::from(bounds.size.width);
                    let height = f32::from(bounds.size.height);
                    if width < 16.0 || height < 4.0 {
                        return;
                    }
                    let bar_w = 2.0_f32;
                    let gap = 2.5_f32;
                    let step = bar_w + gap;
                    let visible = ((width / step).floor() as usize).clamp(8, MAX_VISIBLE_BARS);
                    let total_w = visible as f32 * bar_w + (visible.saturating_sub(1) as f32) * gap;
                    let start_x = f32::from(bounds.origin.x) + ((width - total_w) * 0.5).max(0.0);
                    let center_y = f32::from(bounds.origin.y) + height * 0.5;
                    let pad = visible.saturating_sub(data.len());
                    let data_start = data.len().saturating_sub(visible);

                    for idx in 0..visible {
                        let sample = if idx < pad {
                            0.0
                        } else {
                            data[data_start + (idx - pad)]
                        };
                        let left_fade = if idx < 6 {
                            0.25 + 0.75 * (idx as f32 / 6.0)
                        } else {
                            1.0
                        };
                        let right_rem = visible.saturating_sub(1 + idx);
                        let right_fade = if right_rem < 4 {
                            0.45 + 0.55 * (right_rem as f32 / 4.0)
                        } else {
                            1.0
                        };
                        let edge = left_fade * right_fade;
                        let h = waveform_bar_height(sample, max_height);
                        let color = if sample < SILENCE_FLOOR {
                            dot_color.opacity(0.45 * edge)
                        } else {
                            let base = if sample > 0.45 { strong_bar } else { soft_bar };
                            base.opacity((0.68 + sample * 0.32).min(1.0) * edge)
                        };
                        let x = start_x + idx as f32 * step;
                        let y = center_y - h * 0.5;
                        let mut quad = fill(
                            Bounds::new(point(px(x), px(y)), size(px(bar_w), px(h))),
                            color,
                        );
                        quad.corner_radii = Corners::all(px(1.0));
                        window.paint_quad(quad);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Runs a lightweight 50ms redraw timer ONLY while this composer slot is actively dictating.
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
                        .timer(Duration::from_millis(50))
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
    pub has_content: bool,
}

/// Renders the inline live transcript area at the top of the Composer pill while dictating:
/// finalized text in `text_primary`, live unfinalized tail inline in `accent`, zero chrome box.
pub(super) fn render_voice_transcript_area(
    slot_tag: &str,
    draft_text: &str,
    partial_text: &str,
    palette: &SagePalette,
) -> AnyElement {
    let base = draft_text.trim_end();
    let interim = partial_text.trim();
    let accent = palette.accent;

    let body = div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .text_size(px(13.5))
        .line_height(px(21.0));

    let content = if base.is_empty() && interim.is_empty() {
        body.text_color(palette.text_placeholder)
            .child("Listening...")
    } else if interim.is_empty() {
        body.text_color(palette.text_primary).child(base.to_owned())
    } else if base.is_empty() {
        body.text_color(accent).child(interim.to_owned())
    } else {
        let joined = if base.ends_with(char::is_whitespace) {
            format!("{base}{interim}")
        } else {
            format!("{base} {interim}")
        };
        let tail_start = joined.len().saturating_sub(interim.len());
        let tail_end = joined.len();
        body.text_color(palette.text_primary)
            .child(StyledText::new(joined).with_highlights(vec![(
                tail_start..tail_end,
                HighlightStyle {
                    color: Some(accent),
                    ..Default::default()
                },
            )]))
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

/// Renders the sleek bottom dictation bar replacing the composer toolbar while dictating:
/// `[×]` cancel | full-width scrolling live waveform | `[■]` stop & keep | `[↑]` stop & send.
pub(super) fn render_voice_dictation_footer(
    props: &VoiceBarProps<'_>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = props.slot_tag;
    let (cancel_c, stop_c, send_c) = (composer.clone(), composer.clone(), composer.clone());
    let send_enabled = props.has_content
        || !props.draft_text.trim().is_empty()
        || !props.partial_text.trim().is_empty();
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
                    22.0,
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
                        .border_color(palette.hairline_strong)
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(fill_active))
                        .tooltip(|window, cx| Tooltip::new("Stop & keep text").build(window, cx))
                        .on_click(move |_, win, cx| {
                            stop_c.update(cx, |c, cx| c.stop_voice_and_keep(win, cx));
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

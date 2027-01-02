//! Scrolling full-width 30 fps live waveform canvas, high-contrast sky-blue active word color,
//! and word-by-word display segmentation for Composer and Annotation dictation surfaces.

use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Corners, Div, HighlightStyle, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, SharedString, Stateful, Styled as _, StyledText,
    Task, canvas, div, fill, point, px, rgb, size,
};
use gpui_component::h_flex;

use sage_gpui_core::state::append_voice_transcript;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::Labeled as _;

const SILENCE_FLOOR: f32 = 0.04;
const MAX_VISIBLE_BARS: usize = 96;
const MAX_ACTIVE_TAIL_WORDS: usize = 2;

/// High-contrast accent highlight for ONLY the 1–2 actively streaming words, derived from palette.
pub fn voice_active_word_color(palette: &SagePalette) -> Hsla {
    palette.accent_text
}

pub(crate) fn redraw_while_dictating<V: 'static>(
    redraw: &mut Option<Task<()>>,
    dictating: bool,
    is_dictating: fn(&V, &App) -> bool,
    cx: &mut Context<V>,
) {
    if !dictating {
        *redraw = None;
    } else if redraw.as_ref().is_none_or(Task::is_ready) {
        *redraw = Some(cx.spawn(async move |view, cx| {
            loop {
                let next_frame = Duration::from_millis(33);
                cx.background_executor().timer(next_frame).await;
                let is_on = view.update(cx, |view, cx| {
                    let is_on = is_dictating(view, cx);
                    if is_on {
                        cx.notify();
                    }
                    is_on
                });
                if !is_on.unwrap_or(false) {
                    break;
                }
            }
        }));
    }
}

pub(crate) fn dictated_words(
    (confirmed, tail): (String, String),
    caret_opacity: f32,
    palette: &SagePalette,
) -> StyledText {
    let in_color = |color| HighlightStyle {
        color: Some(color),
        ..Default::default()
    };
    let mut text = confirmed;
    if !text.is_empty() && !tail.is_empty() {
        text.push(' ');
    }
    let tail_at = text.len();
    text.push_str(&tail);
    let tail_end = text.len();
    text.push('\u{200A}');
    let caret_at = text.len();
    text.push('|');
    let caret = in_color(palette.text_primary.opacity(caret_opacity));
    let tail = (
        tail_at..tail_end,
        in_color(voice_active_word_color(palette)),
    );
    let highlights = [tail, (caret_at..text.len(), caret)];
    let highlights = highlights
        .into_iter()
        .filter(|(range, _)| !range.is_empty());
    StyledText::new(text).with_highlights(highlights)
}

pub(crate) fn round_button(
    id: impl Into<SharedString>,
    size: f32,
    label: &'static str,
) -> Stateful<Div> {
    h_flex()
        .id(id.into())
        .size(px(size))
        .flex_shrink_0()
        .rounded_full()
        .justify_center()
        .labeled(label)
}

/// Splits the live dictation transcript into `(confirmed_white_text, active_blue_tail)`.
///
/// Merges `draft_text` + LocalAgreement `stable_partial` into confirmed text and guarantees
/// `active_blue_tail` holds at most the last 1–2 words so multi-word clauses never flash blue.
pub fn split_voice_display_segments(
    draft_text: &str,
    stable_partial: &str,
    unstable_tail: &str,
    fallback_partial: &str,
) -> (String, String) {
    let draft = draft_text.trim_end();
    let (raw_stable, raw_unstable) =
        if !stable_partial.trim().is_empty() || !unstable_tail.trim().is_empty() {
            (stable_partial.trim(), unstable_tail.trim())
        } else {
            ("", fallback_partial.trim())
        };

    let mut confirmed = append_voice_transcript(draft, raw_stable);
    let tail_words: Vec<&str> = raw_unstable.split_whitespace().collect();
    if tail_words.len() <= MAX_ACTIVE_TAIL_WORDS {
        return (confirmed, tail_words.join(" "));
    }
    let split = tail_words.len() - MAX_ACTIVE_TAIL_WORDS;
    let promoted = tail_words[..split].join(" ");
    confirmed = append_voice_transcript(&confirmed, &promoted);
    (confirmed, tail_words[split..].join(" "))
}

/// Maps a normalized `[0.0, 1.0]` waveform sample to a centered bar height in pixels.
/// Silence (`< 0.04`) renders as a crisp `2px` dot; speech scales smoothly up to `max_height`.
pub(crate) fn waveform_bar_height(sample: f32, max_height: f32) -> f32 {
    if !sample.is_finite() || sample < SILENCE_FLOOR {
        2.0
    } else {
        (3.0 + sample.clamp(0.0, 1.0) * (max_height - 3.0)).clamp(3.0, max_height)
    }
}

/// Renders a full-width scrolling neutral dot-to-bar waveform that spans the available width.
pub(crate) fn render_scrolling_waveform(
    samples: &[f32],
    max_height: f32,
    palette: &SagePalette,
) -> AnyElement {
    let data: Vec<f32> = samples.to_vec();
    let dot_color: Hsla = if palette.is_dark {
        rgb(0x464950).into()
    } else {
        palette.text_dim
    };
    let soft_bar: Hsla = if palette.is_dark {
        rgb(0x8A8D96).into()
    } else {
        palette.text_muted
    };
    let strong_bar: Hsla = if palette.is_dark {
        rgb(0xA6AAB4).into()
    } else {
        palette.text_secondary
    };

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
                    let base_step = 4.5_f32;
                    let visible =
                        ((width / base_step).floor() as usize).clamp(12, MAX_VISIBLE_BARS);
                    let step = if visible == MAX_VISIBLE_BARS {
                        ((width - bar_w) / (visible.saturating_sub(1).max(1) as f32))
                            .clamp(base_step, 6.2)
                    } else {
                        base_step
                    };
                    let total_w = bar_w + (visible.saturating_sub(1) as f32) * step;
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
                            dot_color.opacity(0.75 * edge)
                        } else {
                            let base = if sample > 0.55 { strong_bar } else { soft_bar };
                            base.opacity((0.76 + sample * 0.24).min(1.0) * edge)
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

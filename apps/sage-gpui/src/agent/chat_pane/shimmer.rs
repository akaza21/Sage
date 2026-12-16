//! T3-Code-style left-to-right luminous text shimmer for active running tool calls & thinking.
//!
//! Uses a single native GPUI `StyledText` with quantized highlight runs so there is zero layout
//! shift, minimal allocation, and zero CPU work when `live == false`.

use std::f32::consts::PI;
use std::ops::Range;

use gpui::{
    AnyElement, HighlightStyle, Hsla, IntoElement as _, ParentElement as _, Styled as _,
    StyledText, div, hsla, px,
};
use gpui_component::h_flex;

use crate::theme::SagePalette;

const CYCLE_MS: i64 = 1_650;
const MAX_SHIMMER_CHARS: usize = 160;
const BAND_HALF_WIDTH: f32 = 0.18;
const QUANT_STEPS: usize = 4;

/// Periodic `[0.0, 1.0)` sweep phase derived from the system clock (shared across all live rows).
pub(super) fn shimmer_phase_now() -> f32 {
    let ms = sage_core::time::now_millis().rem_euclid(CYCLE_MS);
    (ms as f32) / (CYCLE_MS as f32)
}

fn lerp_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    // Keep hue from the glow target when base is achromatic so grey -> bright white stays neutral.
    let h = if a.s < 0.02 {
        b.h
    } else if b.s < 0.02 {
        a.h
    } else {
        a.h + (b.h - a.h) * t
    };
    Hsla {
        h,
        s: a.s + (b.s - a.s) * t,
        l: a.l + (b.l - a.l) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

/// Renders `text` with a smooth left-to-right light sweep when `live` is true, or plain text when idle.
pub(super) fn render_shimmer_text(
    text: &str,
    live: bool,
    phase: f32,
    base: Hsla,
    glow: Hsla,
) -> AnyElement {
    if !live || text.is_empty() {
        return div().child(text.to_owned()).into_any_element();
    }
    let char_count = text.chars().take(MAX_SHIMMER_CHARS).count();
    if char_count == 0 {
        return div().child(text.to_owned()).into_any_element();
    }
    let denom = (char_count.saturating_sub(1)).max(1) as f32;
    let center = -0.22 + phase.clamp(0.0, 1.0) * 1.44;
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::with_capacity(12);
    let mut active: Option<(usize, usize, u8)> = None;

    for (ci, (byte_idx, ch)) in text.char_indices().take(MAX_SHIMMER_CHARS).enumerate() {
        let u = (ci as f32) / denom;
        let dist = (u - center).abs();
        let intensity = if dist < BAND_HALF_WIDTH {
            0.5 * (1.0 + ((dist / BAND_HALF_WIDTH) * PI).cos())
        } else {
            0.0
        };
        let step = (intensity * (QUANT_STEPS as f32)).round() as u8;
        let byte_end = byte_idx + ch.len_utf8();
        match active {
            Some((start, _, prev)) if prev == step => {
                active = Some((start, byte_end, step));
            }
            Some((start, end, prev)) => {
                if prev > 0 {
                    let color = lerp_hsla(base, glow, f32::from(prev) / (QUANT_STEPS as f32));
                    highlights.push((
                        start..end,
                        HighlightStyle {
                            color: Some(color),
                            ..HighlightStyle::default()
                        },
                    ));
                }
                active = Some((byte_idx, byte_end, step));
            }
            None => active = Some((byte_idx, byte_end, step)),
        }
    }
    if let Some((start, end, prev)) = active
        && prev > 0
    {
        let color = lerp_hsla(base, glow, f32::from(prev) / (QUANT_STEPS as f32));
        highlights.push((
            start..end,
            HighlightStyle {
                color: Some(color),
                ..HighlightStyle::default()
            },
        ));
    }
    StyledText::new(text.to_owned())
        .with_highlights(highlights)
        .into_any_element()
}

/// Renders the live `"Working for Xs"` spinner row at the bottom of an active turn.
pub(super) fn render_working_turn_indicator(
    working_text: &str,
    shimmer_phase: f32,
    palette: &SagePalette,
) -> AnyElement {
    let glow = if palette.is_dark {
        hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    };
    let pulse = 0.4 + 0.6 * ((shimmer_phase * std::f32::consts::TAU).sin() * 0.5 + 0.5);
    h_flex()
        .gap(px(6.0))
        .items_center()
        .text_size(px(13.0))
        .text_color(palette.text_muted)
        .child(crate::loading::render_spinner(
            "working-turn-spin",
            crate::loading::SpinnerSize::Sm,
            palette.accent.opacity(pulse),
            true,
        ))
        .child(render_shimmer_text(
            working_text,
            true,
            shimmer_phase,
            palette.text_muted,
            glow,
        ))
        .into_any_element()
}

//! T3-Code-style left-to-right luminous text shimmer for active running tool calls & thinking.
//!
//! Uses a single native GPUI `StyledText` with quantized highlight runs so there is zero layout
//! shift, minimal allocation, and zero CPU work when `live == false`.

use std::f32::consts::PI;
use std::ops::Range;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, HighlightStyle, Hsla, IntoElement, ParentElement as _,
    Render, RenderOnce, SharedString, Styled as _, StyledText, Subscription, Task, Window, div,
    hsla, px,
};
use gpui_component::h_flex;

use super::format::format_work_duration;
use crate::theme::{SagePalette, ui_px};

const CYCLE_MS: i64 = 1_650;
const MAX_SHIMMER_CHARS: usize = 160;
const BAND_HALF_WIDTH: f32 = 0.18;
const QUANT_STEPS: usize = 4;

/// Periodic `[0.0, 1.0)` sweep phase derived from the system clock (shared across all live rows).
pub(super) fn shimmer_phase_now() -> f32 {
    let ms = sage_core::time::now_millis().rem_euclid(CYCLE_MS);
    (ms as f32) / (CYCLE_MS as f32)
}

/// Isolated animation clock owned by `ChatPane` (`#1422`).
/// Ticking notifies ONLY subscribed live shimmer leaf views, never `ChatPane`, `Transcript`, or `ComposerView`.
pub(super) struct ShimmerClock {
    phase: f32,
    active: bool,
    task: Option<Task<()>>,
    ticks: u64,
}

impl ShimmerClock {
    pub(super) fn new() -> Self {
        Self {
            phase: 0.0,
            active: false,
            task: None,
            ticks: 0,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    pub(super) fn phase(&self) -> f32 {
        self.phase
    }

    pub(super) fn sync(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active && (!active || self.task.is_some()) {
            return;
        }
        self.active = active;
        if !active {
            self.task = None;
            self.phase = 0.0;
            return;
        }
        self.phase = if cx.reduce_motion() {
            0.0
        } else {
            shimmer_phase_now()
        };
        if self.task.is_none() {
            self.task = Some(cx.spawn(async move |this, cx| {
                loop {
                    let ms = cx.update(|cx| if cx.reduce_motion() { 1_000 } else { 60 });
                    cx.background_executor()
                        .timer(Duration::from_millis(ms))
                        .await;
                    let keep = this
                        .update(cx, |clock, cx| {
                            if !clock.active {
                                clock.task = None;
                                return false;
                            }
                            clock.phase = if cx.reduce_motion() {
                                0.0
                            } else {
                                shimmer_phase_now()
                            };
                            clock.ticks = clock.ticks.saturating_add(1);
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            }));
        }
    }
}

#[derive(Clone, PartialEq)]
enum ShimmerMode {
    Text {
        text: SharedString,
        base: Hsla,
    },
    Working {
        started_at_ms: i64,
        prefix: &'static str,
        suffix: &'static str,
        fallback: &'static str,
        min_elapsed_ms: i64,
    },
    PulseLabel {
        text: SharedString,
        base: Hsla,
    },
}

struct ShimmerHost {
    clock: Entity<ShimmerClock>,
    mode: ShimmerMode,
    palette: SagePalette,
    _sub: Subscription,
}

impl ShimmerHost {
    fn new(
        clock: Entity<ShimmerClock>,
        mode: ShimmerMode,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.observe(&clock, |_, _, cx| cx.notify());
        Self {
            clock,
            mode,
            palette,
            _sub: sub,
        }
    }
}

impl Render for ShimmerHost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let clock = self.clock.read(cx);
        let live = clock.is_active() && !cx.reduce_motion();
        let phase = if live { clock.phase() } else { 0.0 };
        match &self.mode {
            ShimmerMode::Text { text, base } => {
                render_shimmer_text(text.as_ref(), live, phase, *base, &self.palette)
            }
            ShimmerMode::Working {
                started_at_ms,
                prefix,
                suffix,
                fallback,
                min_elapsed_ms,
            } => {
                let now = sage_core::time::now_millis();
                let elapsed = now.saturating_sub(*started_at_ms);
                let label = if elapsed >= *min_elapsed_ms {
                    format_work_duration(*started_at_ms, now).map_or_else(
                        || (*fallback).to_owned(),
                        |d| format!("{prefix}{d}{suffix}"),
                    )
                } else {
                    (*fallback).to_owned()
                };
                render_working_turn_indicator(&label, live, phase, &self.palette)
            }
            ShimmerMode::PulseLabel { text, base } => {
                let wave = if live {
                    0.5 + 0.5 * (phase * std::f32::consts::TAU).sin()
                } else {
                    1.0
                };
                div()
                    .text_size(ui_px(12.5))
                    .text_color(base.opacity(0.7 + 0.3 * wave))
                    .child(text.clone())
                    .into_any_element()
            }
        }
    }
}

#[derive(IntoElement)]
struct LiveShimmerLeaf {
    key: SharedString,
    clock: Entity<ShimmerClock>,
    mode: ShimmerMode,
    palette: SagePalette,
}

impl RenderOnce for LiveShimmerLeaf {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            key,
            clock,
            mode,
            palette,
        } = self;
        let host = window.use_keyed_state(key, cx, |_, cx| {
            ShimmerHost::new(clock.clone(), mode.clone(), palette, cx)
        });
        host.update(cx, |h, _| {
            if h.mode != mode
                || h.palette.is_dark != palette.is_dark
                || h.palette.accent != palette.accent
            {
                h.mode = mode;
                h.palette = palette;
            }
        });
        host
    }
}

pub(super) fn render_live_shimmer_text(
    key: impl Into<SharedString>,
    text: &str,
    live: bool,
    clock: Option<&Entity<ShimmerClock>>,
    base: Hsla,
    palette: &SagePalette,
) -> AnyElement {
    if !live || text.is_empty() {
        return div().child(text.to_owned()).into_any_element();
    }
    let Some(clock) = clock else {
        return render_shimmer_text(text, true, 0.0, base, palette);
    };
    LiveShimmerLeaf {
        key: key.into(),
        clock: clock.clone(),
        mode: ShimmerMode::Text {
            text: SharedString::from(text.to_owned()),
            base,
        },
        palette: *palette,
    }
    .into_any_element()
}

pub(super) struct WorkingIndicatorSpec {
    pub started_at_ms: i64,
    pub prefix: &'static str,
    pub suffix: &'static str,
    pub fallback: &'static str,
    pub min_elapsed_ms: i64,
}

pub(super) fn render_live_working_indicator(
    key: impl Into<SharedString>,
    spec: WorkingIndicatorSpec,
    clock: Option<&Entity<ShimmerClock>>,
    palette: &SagePalette,
) -> AnyElement {
    let Some(clock) = clock else {
        return render_working_turn_indicator(spec.fallback, false, 0.0, palette);
    };
    LiveShimmerLeaf {
        key: key.into(),
        clock: clock.clone(),
        mode: ShimmerMode::Working {
            started_at_ms: spec.started_at_ms,
            prefix: spec.prefix,
            suffix: spec.suffix,
            fallback: spec.fallback,
            min_elapsed_ms: spec.min_elapsed_ms,
        },
        palette: *palette,
    }
    .into_any_element()
}

pub(super) fn render_live_pulse_label(
    key: impl Into<SharedString>,
    label: String,
    running: bool,
    clock: Option<&Entity<ShimmerClock>>,
    palette: &SagePalette,
) -> AnyElement {
    if !running {
        return div()
            .text_size(ui_px(12.5))
            .text_color(palette.text_muted)
            .child(label)
            .into_any_element();
    }
    let Some(clock) = clock else {
        return div()
            .text_size(ui_px(12.5))
            .text_color(palette.text_secondary)
            .child(label)
            .into_any_element();
    };
    LiveShimmerLeaf {
        key: key.into(),
        clock: clock.clone(),
        mode: ShimmerMode::PulseLabel {
            text: SharedString::from(label),
            base: palette.text_secondary,
        },
        palette: *palette,
    }
    .into_any_element()
}

fn lerp_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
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
    palette: &SagePalette,
) -> AnyElement {
    if !live || text.is_empty() {
        return div().child(text.to_owned()).into_any_element();
    }
    let char_count = text.chars().take(MAX_SHIMMER_CHARS).count();
    if char_count == 0 {
        return div().child(text.to_owned()).into_any_element();
    }
    let glow = if palette.is_dark {
        hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    };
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

/// Renders the live `"Working for Xs"` row at the bottom of an active turn.
pub(super) fn render_working_turn_indicator(
    working_text: &str,
    live: bool,
    shimmer_phase: f32,
    palette: &SagePalette,
) -> AnyElement {
    h_flex()
        .gap(px(6.0))
        .items_center()
        .text_size(ui_px(13.0))
        .text_color(palette.text_muted)
        .child(crate::ui::status_mark(crate::ui::Status::Running, palette))
        .child(render_shimmer_text(
            working_text,
            live,
            shimmer_phase,
            palette.text_muted,
            palette,
        ))
        .into_any_element()
}

//! Live voice dictation speaking indicator inside the Composer: pulsing red recording dot,
//! reactive 12-bar RMS waveform, elapsed timer, live interim transcript preview, and
//! `Cancel` / `Stop & Insert` controls.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};

use super::ComposerView;
use crate::agent::resolve_slot_chat_id;
use crate::state::{DRAFT_CHAT_KEY, VoiceLiveMetrics, WorkbenchState};
use crate::theme::SagePalette;

/// Formats elapsed recording duration cleanly as `M:SS` (e.g. `0:04`, `1:12`).
pub(super) fn format_recording_elapsed(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Computes pixel heights (`4.0..=18.0`) for the 12 animated audio-level bars from live RMS
/// telemetry plus a gentle breathing wave so the user always sees live capture activity.
pub(super) fn waveform_bar_heights(
    level_bars: &[f32; 12],
    speaking: bool,
    phase_ms: i64,
) -> [f32; 12] {
    let t = (phase_ms.rem_euclid(1_600) as f32) / 1_600.0 * std::f32::consts::TAU;
    let mut out = [4.0f32; 12];
    for (idx, dst) in out.iter_mut().enumerate() {
        let measured = level_bars[idx].clamp(0.0, 1.0);
        let wave = ((t + idx as f32 * 0.55).sin() * 0.5 + 0.5) * if speaking { 0.25 } else { 0.14 };
        let combined = (measured * 0.92 + wave).clamp(0.0, 1.0);
        *dst = (4.0 + combined * 14.0).clamp(4.0, 18.0);
    }
    out
}

/// Runs a lightweight 80ms redraw timer ONLY while this composer slot is actively dictating.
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
                        .timer(Duration::from_millis(80))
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
    pub narrow: bool,
    pub metrics: VoiceLiveMetrics,
    pub partial_text: &'a str,
}

/// Renders the unmistakable live speaking bar inside the Composer while dictation is active.
pub(super) fn render_voice_dictation_bar(
    props: &VoiceBarProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = props.slot_tag;
    let now_ms = sage_core::time::now_millis();
    let pulse =
        0.5 + 0.5 * ((now_ms.rem_euclid(1_200) as f32 / 1_200.0) * std::f32::consts::TAU).sin();
    let halo_alpha = (0.18 + 0.24 * pulse + props.metrics.rms.min(0.4) * 0.4).min(0.55);
    let heights = waveform_bar_heights(&props.metrics.level_bars, props.metrics.speaking, now_ms);
    let status_label = if props.metrics.speaking {
        "Speaking…"
    } else if props.metrics.model_loaded {
        "Listening…"
    } else {
        "Starting mic…"
    };
    let elapsed_label = format_recording_elapsed(props.metrics.elapsed_secs);
    let partial = props.partial_text.trim();

    let (cancel_st, stop_st) = (state.clone(), state.clone());
    let hover = palette.row_hover;

    let mut bars = h_flex().items_center().gap(px(2.5)).h(px(18.0));
    for (i, h) in heights.into_iter().enumerate() {
        let active_bar = props.metrics.level_bars[i] > 0.08 || props.metrics.speaking;
        bars = bars.child(div().w(px(2.5)).h(px(h)).rounded_full().bg(if active_bar {
            palette.danger
        } else {
            palette.danger.opacity(0.45)
        }));
    }

    let controls = h_flex()
        .gap(px(6.0))
        .items_center()
        .flex_shrink_0()
        .child(
            h_flex()
                .id(SharedString::from(format!("comp-voice-cancel-{slot_tag}")))
                .h(px(24.0))
                .px(px(9.0))
                .rounded_full()
                .bg(palette.fill_soft)
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    cancel_st.update(cx, |s, cx| s.stop_voice_dictation_with_mode(false, cx));
                })
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .child("Cancel"),
                ),
        )
        .child(
            h_flex()
                .id(SharedString::from(format!("comp-voice-stop-{slot_tag}")))
                .h(px(24.0))
                .px(px(10.0))
                .gap(px(5.0))
                .rounded_full()
                .bg(palette.danger)
                .items_center()
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .on_click(move |_, _, cx| {
                    stop_st.update(cx, |s, cx| s.stop_voice_dictation_with_mode(true, cx));
                })
                .child(
                    Icon::new(IconName::Square)
                        .size(px(9.0))
                        .text_color(palette.text_inverse),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_inverse)
                        .child(if props.narrow {
                            "Insert"
                        } else {
                            "Stop & Insert"
                        }),
                ),
        );

    v_flex()
        .id(SharedString::from(format!("comp-voice-bar-{slot_tag}")))
        .mx(px(10.0))
        .mt(px(10.0))
        .px(px(10.0))
        .py(px(7.0))
        .gap(px(6.0))
        .rounded(px(12.0))
        .bg(palette.danger_surface.opacity(0.75))
        .border_1()
        .border_color(palette.danger.opacity(0.35))
        .child(
            h_flex()
                .w_full()
                .gap(px(8.0))
                .items_center()
                .flex_wrap()
                .child(
                    h_flex()
                        .size(px(16.0))
                        .rounded_full()
                        .bg(palette.danger.opacity(halo_alpha))
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(div().size(px(8.0)).rounded_full().bg(palette.danger)),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(status_label),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child(elapsed_label),
                )
                .child(bars)
                .child(div().flex_1())
                .child(controls),
        )
        .when(!partial.is_empty(), |col| {
            col.child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(4.0))
                    .whitespace_normal()
                    .text_size(px(12.5))
                    .text_color(palette.text_secondary)
                    .child(format!("“{partial}”")),
            )
        })
        .into_any_element()
}

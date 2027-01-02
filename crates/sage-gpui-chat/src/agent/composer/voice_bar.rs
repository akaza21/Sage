//! Calm inline live voice dictation UI for the Composer pill:
//! - Word-by-word inline live transcript: confirmed text in `text_primary`, ONLY the active
//!   1–2 unstable words in crisp sky-blue (`#60A5FA` dark / `#2563EB` light) + live blinking caret
//! - Full-width 30 fps scrolling waveform (`×` cancel | 96-sample dot-to-bar | `■` keep | `↑` send)

#[path = "voice_waveform.rs"]
mod waveform;

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, h_flex};

pub(crate) use self::waveform::{
    dictated_words, redraw_while_dictating, render_scrolling_waveform, round_button,
};
pub use self::waveform::{split_voice_display_segments, voice_active_word_color};
use super::ComposerView;
use super::pill_props::PillProps;
use sage_gpui_core::state::VoiceLiveMetrics;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Named as _, picks, tinted_icon, words};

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
    props: &PillProps<'_>,
    metrics: &VoiceLiveMetrics,
    palette: &SagePalette,
) -> AnyElement {
    let voice = &props.workbench.voice_state;
    let spoken = split_voice_display_segments(
        props.draft_text,
        &voice.stable_partial_text,
        &voice.unstable_tail_text,
        &voice.partial_text,
    );
    let active_blue = voice_active_word_color(palette);
    let caret = caret_opacity(metrics);

    let content = if spoken.0.is_empty() && spoken.1.is_empty() {
        let pulse_phase = ((metrics.elapsed_ms / 240) % 4) as f32;
        let dot_opacity = 0.45 + 0.55 * (1.0 - ((pulse_phase - 1.5).abs() / 1.5));
        let dot_opacity = if metrics.speaking { 1.0 } else { dot_opacity };
        let status = if metrics.stopping {
            "Finishing…"
        } else if !metrics.model_loaded && metrics.elapsed_ms > 450 {
            "Listening (warming voice model)…"
        } else {
            "Listening…"
        };
        let dot = div().size(px(7.0)).rounded_full();
        h_flex()
            .gap(px(8.0))
            .items_center()
            .child(dot.bg(active_blue.opacity(dot_opacity)))
            .child(words(13.5, palette.text_placeholder, status).line_height(ui_px(21.0)))
    } else {
        let spoken = dictated_words(spoken, caret, palette);
        words(13.5, palette.text_primary, spoken)
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .line_height(ui_px(21.0))
    };

    div()
        .named(format!("comp-voice-transcript-{}", props.view.slot.tag()))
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
    props: &PillProps<'_>,
    metrics: &VoiceLiveMetrics,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = props.view.slot.tag();
    let stopping = metrics.stopping;
    let partial = &props.workbench.voice_state.partial_text;
    let send_enabled = !stopping
        && (props.has_content || !props.draft_text.trim().is_empty() || !partial.trim().is_empty());
    let active_blue = voice_active_word_color(palette);
    let stop_border = if metrics.speaking && !stopping {
        active_blue.opacity(0.65)
    } else if !metrics.model_loaded && !stopping {
        active_blue.opacity(0.35)
    } else {
        palette.hairline_strong
    };
    let (row_selected, fill_active) = (palette.row_selected, palette.fill_active);
    let button =
        |name: &str, label| round_button(format!("comp-voice-{name}-{slot_tag}"), 32.0, label);
    let cancel = button("cancel", "Cancel dictation")
        .bg(palette.row_hover)
        .border_1()
        .border_color(palette.hairline_strong)
        .cursor_pointer()
        .hover(move |s| s.bg(row_selected))
        .on_click(picks(composer, ComposerView::cancel_voice_dictation))
        .child(tinted_icon(IconName::Close, 14.0, palette.text_primary));
    let square = div().size(px(10.0)).rounded(px(2.5));
    let keep = button("stop", "Stop & keep text")
        .bg(row_selected)
        .border_1()
        .border_color(stop_border)
        .map(|button| {
            if stopping {
                return button.opacity(0.55);
            }
            button
                .cursor_pointer()
                .hover(move |s| s.bg(fill_active))
                .on_click(picks(composer, ComposerView::stop_voice_and_keep))
        })
        .child(square.bg(palette.text_primary));
    let (fill, arrow) = if send_enabled {
        (palette.text_primary, palette.window)
    } else {
        (
            palette.text_primary.opacity(0.32),
            palette.window.opacity(0.6),
        )
    };
    let send = button("send", "Stop & send")
        .bg(fill)
        .when(send_enabled, |button| {
            button
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .on_click(picks(composer, ComposerView::stop_voice_and_send))
        })
        .child(tinted_icon(IconName::ArrowUp, 16.0, arrow));
    let wave = render_scrolling_waveform(&metrics.waveform_samples, 26.0, palette);

    h_flex()
        .w_full()
        .h(px(48.0))
        .px(px(12.0))
        .pb(px(4.0))
        .gap(px(10.0))
        .items_center()
        .child(cancel)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .px(px(4.0))
                .items_center()
                .child(wave),
        )
        .child(
            h_flex()
                .gap(px(8.0))
                .items_center()
                .flex_shrink_0()
                .child(keep)
                .child(send),
        )
        .into_any_element()
}

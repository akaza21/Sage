//! Calm neutral live voice dictation strip (`×` cancel | 30 fps scrolling dot-to-bar waveform |
//! `■` stop & keep) rendered inside the Annotation Composer while `VoiceTarget::Annotation` is active.

use gpui::{
    AnyElement, App, ClickEvent, Entity, FontWeight, HighlightStyle, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledText, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};

use crate::agent::composer::{
    render_scrolling_waveform, split_voice_display_segments, voice_active_word_color,
};
use crate::state::{AnnotationVoiceSnapshot, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

/// Compact neutral scrolling-waveform strip rendered inside the Annotation Composer while
/// `VoiceTarget::Annotation` is active.
pub fn render_annotation_voice_strip(
    target_id: &str,
    snap: &AnnotationVoiceSnapshot,
    state: &Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let (confirmed, active_tail) = split_voice_display_segments(
        "",
        &snap.stable_interim_text,
        &snap.unstable_tail_text,
        &snap.interim_text,
    );
    let has_text = !confirmed.is_empty() || !active_tail.is_empty();
    let active_blue = voice_active_word_color(p);
    let caret_alpha = if snap.speaking || (snap.elapsed_ms / 530).is_multiple_of(2) {
        0.88
    } else {
        0.16
    };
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
        .when(has_text, |col| {
            let mut text = String::new();
            let mut highlights = Vec::new();
            if !confirmed.is_empty() {
                text.push_str(&confirmed);
            }
            if !active_tail.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                let start = text.len();
                text.push_str(&active_tail);
                let end = text.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: Some(active_blue),
                        ..Default::default()
                    },
                ));
            }
            text.push('\u{200A}');
            let c_start = text.len();
            text.push('|');
            highlights.push((
                c_start..text.len(),
                HighlightStyle {
                    color: Some(p.text_primary.opacity(caret_alpha)),
                    ..Default::default()
                },
            ));
            col.child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(2.0))
                    .whitespace_normal()
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(p.text_primary)
                    .child(StyledText::new(text).with_highlights(highlights)),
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
                        .labeled("Cancel dictation")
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
                .child(render_scrolling_waveform(&snap.waveform_samples, 18.0, p))
                .child(
                    h_flex()
                        .id(SharedString::from(format!("ann-voice-done-{target_id}")))
                        .size(px(26.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(p.row_selected)
                        .border_1()
                        .border_color(if snap.speaking {
                            active_blue.opacity(0.6)
                        } else {
                            p.hairline_strong
                        })
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(fill_active))
                        .labeled("Stop & keep text")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            done_st.update(cx, |s, cx| s.stop_annotation_voice_dictation(cx));
                        })
                        .child(div().size(px(8.5)).rounded(px(2.0)).bg(p.text_primary)),
                ),
        )
        .into_any_element()
}

pub(super) struct ComposerIconBtnSpec {
    pub id: String,
    pub dbg: &'static str,
    pub icon: IconName,
    pub fg: Hsla,
    pub bg: Option<Hsla>,
    pub hover: Hsla,
    pub label: &'static str,
}

pub(super) fn composer_icon_btn(
    spec: ComposerIconBtnSpec,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let dbg = spec.dbg;
    let hover = spec.bg.unwrap_or(spec.hover);
    h_flex()
        .id(SharedString::from(spec.id))
        .debug_selector(move || dbg.into())
        .size(px(28.0))
        .rounded_full()
        .when_some(spec.bg, |d, c| d.bg(c))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .labeled(spec.label)
        .on_click(on_click)
        .child(Icon::new(spec.icon).size(px(14.0)).text_color(spec.fg))
        .into_any_element()
}

pub(super) struct ComposerPillBtnSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub bg: Option<Hsla>,
    pub fg: Hsla,
    pub border: Option<Hsla>,
    pub hover_bg: Option<Hsla>,
    pub enabled: bool,
}

pub(super) fn composer_pill_btn(
    spec: ComposerPillBtnSpec,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let id = spec.id;
    let hover_bg = spec.hover_bg;
    h_flex()
        .id(id)
        .debug_selector(move || id.into())
        .h(px(28.0))
        .px(px(if spec.bg.is_some() { 14.0 } else { 12.0 }))
        .rounded_full()
        .when_some(spec.bg, |d, c| d.bg(c))
        .when_some(spec.border, |d, c| d.border_1().border_color(c))
        .items_center()
        .justify_center()
        .text_size(px(12.0))
        .font_weight(if spec.bg.is_some() {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(spec.fg)
        .labeled(spec.label)
        .when(spec.enabled, |d| {
            d.cursor_pointer()
                .hover(move |s| match hover_bg {
                    Some(h) => s.bg(h),
                    None => s.opacity(0.9),
                })
                .on_click(on_click)
        })
        .when(!spec.enabled, |d| d.opacity(0.4))
        .child(spec.label)
        .into_any_element()
}

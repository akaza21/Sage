//! Shared onboarding UI blocks (welcome hero, capability cards,
//! offline voice quick-download card, and calm pill buttons).

use gpui::{
    AnyElement, App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_voice::PARAKEET_TDT_V3_DISPLAY_NAME;

use super::ui::{card_row, card_surface, linear_card};
use crate::state::VoiceUiState;
use crate::theme::{SagePalette, sage_mark_icon};

#[derive(Debug, Clone, Copy)]
pub(crate) struct OnboardingVoiceProbe {
    pub supported: bool,
    pub ready: bool,
    pub expected_bytes: u64,
}

const CAPABILITIES: &[(&str, &str, IconName)] = &[
    (
        "Multiple Coding Agents",
        "Run Claude Code, Codex, Antigravity, Pi, OpenCode, or custom agents side by side.",
        IconName::Bot,
    ),
    (
        "Fast Local Storage",
        "Native desktop speed with local chat history stored on your device.",
        IconName::Cpu,
    ),
    (
        "Editor & Source Control",
        "Switch to Editor mode for Explorer, Search, Git diffs, and the integrated terminal.",
        IconName::File,
    ),
    (
        "Offline Voice & Live Preview",
        "On-device voice dictation and on-demand Browser Preview.",
        IconName::Mic,
    ),
];

pub(crate) fn render_welcome_hero(palette: SagePalette) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(14.0))
        .child(
            div()
                .size(px(42.0))
                .rounded(px(10.0))
                .bg(card_surface(palette))
                .border_1()
                .border_color(palette.hairline_strong)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(sage_mark_icon(22.0, palette.accent)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(18.0))
                        .font_semibold()
                        .text_color(palette.text_primary)
                        .child("Your local-first AI coding workbench"),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .text_color(palette.text_muted)
                        .child("Run coding agents side by side, inspect diffs, edit code, and keep every session stored locally."),
                ),
        )
        .into_any_element()
}

pub(crate) fn render_capability_grid(palette: SagePalette) -> AnyElement {
    h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(10.0))
        .children(CAPABILITIES.iter().map(|(title, body, icon)| {
            v_flex()
                .flex_1()
                .min_w(px(260.0))
                .p(px(14.0))
                .gap(px(6.0))
                .rounded(px(10.0))
                .bg(card_surface(palette))
                .border_1()
                .border_color(palette.hairline)
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(icon.clone())
                                .size(px(15.0))
                                .text_color(palette.text_muted),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_medium()
                                .text_color(palette.text_primary)
                                .child(*title),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(palette.text_muted)
                        .child(*body),
                )
        }))
        .into_any_element()
}

pub(crate) fn render_voice_launch_card(
    probe: Option<OnboardingVoiceProbe>,
    voice_ui: &VoiceUiState,
    palette: SagePalette,
    on_download: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let supported = probe.is_some_and(|p| p.supported);
    let ready = probe.is_some_and(|p| p.ready);
    let size_mb = probe
        .map(|p| format!("{:.0} MB", p.expected_bytes as f64 / (1024.0 * 1024.0)))
        .unwrap_or_else(|| "653 MB".to_owned());
    let is_verifying = voice_ui
        .progress
        .as_ref()
        .is_some_and(|p| p.stage == "verifying");
    let (badge_text, badge_bg, badge_fg) = if voice_ui.downloading {
        (
            if is_verifying {
                "Verifying…"
            } else {
                "Downloading…"
            },
            palette.row_selected,
            palette.text_secondary,
        )
    } else if ready {
        ("Ready", palette.diff_add_bg, palette.success)
    } else if probe.is_some() && !supported {
        ("Unavailable", palette.row_selected, palette.text_muted)
    } else {
        ("Optional", palette.row_selected, palette.text_secondary)
    };
    let ratio = voice_ui.progress.as_ref().map(|p| {
        if p.total_bytes > 0 {
            (p.bytes_downloaded as f64 / p.total_bytes as f64).clamp(0.02, 1.0) as f32
        } else {
            0.05
        }
    });

    linear_card(palette)
        .child(
            card_row()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Icon::new(IconName::Mic)
                                        .size(px(15.0))
                                        .text_color(palette.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_medium()
                                        .text_color(palette.text_primary)
                                        .child("Offline Voice Dictation"),
                                )
                                .child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(1.5))
                                        .rounded_full()
                                        .bg(badge_bg)
                                        .text_size(px(11.0))
                                        .font_medium()
                                        .text_color(badge_fg)
                                        .child(badge_text),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(!ready && !voice_ui.downloading && supported, |row| {
                                    row.child(onboarding_pill_btn(
                                        "onboard-voice-download",
                                        format!("Download ({size_mb})"),
                                        Some(IconName::ArrowDown),
                                        false,
                                        palette,
                                        on_download,
                                    ))
                                })
                                .when(voice_ui.downloading, |row| {
                                    row.child(onboarding_pill_btn(
                                        "onboard-voice-cancel",
                                        "Cancel",
                                        Some(IconName::Close),
                                        false,
                                        palette,
                                        on_cancel,
                                    ))
                                }),
                        ),
                )
                .child(div().text_size(px(12.0)).text_color(palette.text_muted).child(
                    format!(
                        "{PARAKEET_TDT_V3_DISPLAY_NAME} ({size_mb}). Dictate directly into the composer with zero cloud audio; you can download later in Settings -> Voice."
                    ),
                ))
                .when_some(
                    voice_ui.downloading.then_some(ratio.unwrap_or(0.05)),
                    |col, r| {
                        col.child(
                            div()
                                .h(px(4.0))
                                .w_full()
                                .rounded_full()
                                .bg(palette.row_selected)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .bg(palette.text_muted)
                                        .w(relative(r)),
                                ),
                        )
                    },
                ),
        )
        .into_any_element()
}

pub(crate) fn onboarding_pill_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: Option<IconName>,
    primary: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = if primary {
        palette.text_inverse
    } else {
        palette.text_primary
    };
    h_flex()
        .id(id.into())
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(5.0))
        .items_center()
        .flex_shrink_0()
        .whitespace_nowrap()
        .rounded(px(7.0))
        .text_size(px(12.0))
        .font_medium()
        .text_color(fg)
        .cursor_pointer()
        .when(primary, |el| {
            el.bg(palette.accent)
                .hover(move |s| s.bg(palette.accent_hover))
        })
        .when(!primary, |el| {
            el.bg(palette.row_selected)
                .border_1()
                .border_color(palette.hairline_strong)
                .hover(move |s| s.bg(palette.fill_soft))
        })
        .on_click(on_click)
        .when_some(icon, |el, ic| {
            el.child(Icon::new(ic).xsmall().text_color(fg))
        })
        .child(label.into())
        .into_any_element()
}

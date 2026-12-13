//! Pure leaf onboarding cards for Step 1 (Instant Theme & Accent preview picker) and
//! Step 3 (Local device name + optional workspace folder), kept focused under `settings/`.

use gpui::{
    AnyElement, App, ClickEvent, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::UiTheme;

use super::onboarding_ui::onboarding_pill_btn;
use super::ui_metrics::accent_swatch_dot;
use crate::theme::{ACCENT_SWATCHES, AccentSwatch, DarkThemePreset, SagePalette, swatch_for_hex};

pub(crate) fn render_theme_preview_card(
    active_theme: UiTheme,
    dark_preset: DarkThemePreset,
    accent_hex: &str,
    palette: SagePalette,
    on_theme: impl Fn(UiTheme, DarkThemePreset, &mut Window, &mut App) + Clone + 'static,
    on_accent: impl Fn(AccentSwatch, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let active_swatch = swatch_for_hex(accent_hex);
    let themes = [
        (
            "ob-theme-warm",
            "Warm Dark",
            UiTheme::Dark,
            DarkThemePreset::Warm,
            active_theme == UiTheme::Dark && dark_preset == DarkThemePreset::Warm,
        ),
        (
            "ob-theme-orig",
            "Original Dark",
            UiTheme::Dark,
            DarkThemePreset::Original,
            active_theme == UiTheme::Dark && dark_preset == DarkThemePreset::Original,
        ),
        (
            "ob-theme-light",
            "Light",
            UiTheme::Light,
            dark_preset,
            active_theme == UiTheme::Light,
        ),
        (
            "ob-theme-sys",
            "System",
            UiTheme::System,
            dark_preset,
            active_theme == UiTheme::System,
        ),
    ];

    v_flex()
        .p_3()
        .gap_3()
        .rounded(px(10.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(palette.text_primary)
                        .child("Instant Theme & Accent"),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(
                            themes
                                .into_iter()
                                .map(|(id, label, theme, preset, active)| {
                                    let cb = on_theme.clone();
                                    h_flex()
                                        .id(id)
                                        .h(px(26.0))
                                        .px(px(9.0))
                                        .items_center()
                                        .rounded(px(7.0))
                                        .border_1()
                                        .text_xs()
                                        .cursor_pointer()
                                        .when(active, |el| {
                                            el.bg(palette.row_selected)
                                                .border_color(palette.accent)
                                                .text_color(palette.text_primary)
                                                .font_medium()
                                        })
                                        .when(!active, |el| {
                                            el.bg(palette.composer)
                                                .border_color(palette.hairline)
                                                .text_color(palette.text_muted)
                                                .hover(move |s| {
                                                    s.bg(palette.row_hover)
                                                        .text_color(palette.text_primary)
                                                })
                                        })
                                        .on_click(move |_, win, cx| cb(theme, preset, win, cx))
                                        .child(label)
                                }),
                        ),
                ),
        )
        .child(
            h_flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child("Pick an accent color (previewed live)"),
                )
                .child(h_flex().items_center().gap(px(8.0)).children(
                    ACCENT_SWATCHES.iter().copied().map(|swatch| {
                        let selected = active_swatch.is_some_and(|s| s.id == swatch.id);
                        let cb = on_accent.clone();
                        accent_swatch_dot(
                            "ob-accent",
                            swatch,
                            selected,
                            22.0,
                            palette,
                            move |_, win, cx| cb(swatch, win, cx),
                        )
                    }),
                )),
        )
        .into_any_element()
}

pub(crate) fn render_device_card(
    device_input: &Entity<InputState>,
    detected_os: &str,
    palette: SagePalette,
    on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    v_flex()
        .p_3()
        .gap_2()
        .rounded(px(10.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(AssetIcon::Laptop)
                        .small()
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(palette.text_primary)
                        .child("Local device name"),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.text_muted)
                .child(format!(
                    "Shown in the composer footer and sidebar rows. Auto-detected: {detected_os}."
                )),
        )
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h(px(34.0))
                        .px(px(10.0))
                        .items_center()
                        .rounded(px(8.0))
                        .bg(palette.composer)
                        .border_1()
                        .border_color(palette.hairline_strong)
                        .child(
                            div().flex_1().min_w_0().text_size(px(13.0)).child(
                                Input::new(device_input)
                                    .small()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                        ),
                )
                .child(onboarding_pill_btn(
                    "onboard-reset-device",
                    "Reset",
                    Some(IconName::Undo),
                    false,
                    palette,
                    on_reset,
                )),
        )
        .into_any_element()
}

pub(crate) fn sort_onboarding_harnesses(harnesses: &mut [sage_domain::harness::HarnessDefinition]) {
    harnesses.sort_by_key(|h| {
        let primary_rank = match h.id.as_str() {
            "claude-code" => 0u8,
            "codex" => 1,
            "antigravity" => 2,
            "pi" => 3,
            "opencode" => 4,
            _ => 5,
        };
        let ready_rank = match h.install_state.as_str() {
            "available" => 0u8,
            "detecting" => 1,
            "unavailable" => 2,
            _ => 3,
        };
        (primary_rank >= 5, ready_rank, primary_rank)
    });
}

pub(crate) fn render_harnesses_step_header(
    ready_count: usize,
    palette: SagePalette,
    on_custom_acp: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_refresh: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            v_flex()
                .flex_1()
                .min_w(px(220.0))
                .gap(px(2.0))
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(palette.text_primary)
                        .child("Connect your coding harnesses"),
                )
                .child(div().text_xs().text_color(palette.text_muted).child(
                    format!(
                        "{ready_count} ready locally. Toggle visibility, sign in, or pick your default."
                    ),
                )),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(onboarding_pill_btn(
                    "onboard-custom-acp",
                    "Add Custom ACP…",
                    Some(IconName::Plus),
                    false,
                    palette,
                    on_custom_acp,
                ))
                .child(onboarding_pill_btn(
                    "onboard-refresh",
                    "Refresh",
                    Some(IconName::RefreshCw),
                    false,
                    palette,
                    on_refresh,
                )),
        )
        .into_any_element()
}

pub(crate) fn render_workspace_card(
    projects_count: usize,
    palette: SagePalette,
    on_open_folder: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    v_flex()
        .p_3()
        .gap_2()
        .rounded(px(10.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::new(IconName::FolderOpen)
                                .small()
                                .text_color(palette.text_muted),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .child("Add your first workspace folder (optional)"),
                        ),
                )
                .child(onboarding_pill_btn(
                    "onboard-open-folder",
                    "Open folder…",
                    Some(IconName::FolderOpen),
                    false,
                    palette,
                    on_open_folder,
                )),
        )
        .child(div().text_xs().text_color(palette.text_muted).child(
            if projects_count > 0 {
                format!(
                    "{projects_count} workspace folder ready. You can switch or add more anytime."
                )
            } else {
                "Or start projectless right away — you can attach a folder to any chat later."
                    .to_owned()
            },
        ))
        .into_any_element()
}

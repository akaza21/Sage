//! Appearance section for `SettingsView` (theme presets, local device identity, sidebar enrichment).

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_workbench_store::UiTheme;

use super::SettingsView;
use super::ui::{
    action_button, section_header, segment_pill, segmented_bar, setting_row, subcard, toggle_chip,
};
use crate::theme::{DarkThemePreset, SagePalette};

pub(super) fn render_appearance(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (active_theme, dark_preset, detected_os, enrichment) = {
        let s = view.state.read(cx);
        (
            s.theme,
            s.dark_preset,
            s.device_prefs.detected_os_name.clone(),
            s.sidebar_enrichment,
        )
    };
    let is_system = active_theme == UiTheme::System;
    let is_light = active_theme == UiTheme::Light;
    let is_warm_dark = active_theme == UiTheme::Dark && dark_preset == DarkThemePreset::Warm;
    let is_orig_dark = active_theme == UiTheme::Dark && dark_preset == DarkThemePreset::Original;

    let enrich_row =
        |id: &'static str,
         label: &'static str,
         on: bool,
         toggle: fn(&mut sage_workbench_store::SidebarEnrichment)| {
            let st = view.state.clone();
            toggle_chip(id, label, on, palette, move |_, _, cx| {
                st.update(cx, |s, cx| {
                    let mut next = s.sidebar_enrichment;
                    toggle(&mut next);
                    s.set_sidebar_enrichment(next, cx);
                });
            })
        };
    let save_disabled = view.device_name_input.read(cx).value().trim().is_empty();

    v_flex()
        .gap_4()
        .child(section_header(
            "Appearance",
            "Theme palette, local device identity, and sidebar enrichment.",
            palette,
        ))
        .child(
            subcard(palette).child(setting_row(
                "Theme",
                "Linear Calm warm dark (default), Original cool dark, crisp Light, or System.",
                palette,
                segmented_bar(palette)
                    .child(segment_pill(
                        "theme-warm-dark",
                        "Warm Dark",
                        Some(IconName::Moon),
                        is_warm_dark,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.apply_theme_preset(
                                UiTheme::Dark,
                                DarkThemePreset::Warm,
                                window,
                                cx,
                            );
                        }),
                    ))
                    .child(segment_pill(
                        "theme-orig-dark",
                        "Original Dark",
                        None,
                        is_orig_dark,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.apply_theme_preset(
                                UiTheme::Dark,
                                DarkThemePreset::Original,
                                window,
                                cx,
                            );
                        }),
                    ))
                    .child(segment_pill(
                        "theme-light",
                        "Light",
                        Some(IconName::Sun),
                        is_light,
                        palette,
                        cx.listener(move |this, _, window, cx| {
                            this.apply_theme_preset(UiTheme::Light, dark_preset, window, cx);
                        }),
                    ))
                    .child(segment_pill(
                        "theme-system",
                        "System",
                        None,
                        is_system,
                        palette,
                        cx.listener(move |this, _, window, cx| {
                            this.apply_theme_preset(UiTheme::System, dark_preset, window, cx);
                        }),
                    )),
            )),
        )
        .child(
            subcard(palette)
                .gap_2()
                .child(setting_row(
                    "Local Device Name",
                    "Shown in the composer Work in footer, Overview host row, and sidebar rows.",
                    palette,
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(
                            div()
                                .w(px(160.0))
                                .child(Input::new(&view.device_name_input).small()),
                        )
                        .child(action_button(
                            "dev-name-save",
                            "Save",
                            IconName::Check,
                            save_disabled,
                            palette,
                            cx.listener(|this, _, _, cx| this.save_local_device_name(cx)),
                        ))
                        .child(action_button(
                            "dev-name-reset",
                            "Reset",
                            IconName::Undo,
                            false,
                            palette,
                            cx.listener(|this, _, window, cx| {
                                this.reset_local_device_name(window, cx);
                            }),
                        )),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(format!("Auto-detected from OS: {detected_os}")),
                ),
        )
        .child(
            subcard(palette).child(setting_row(
                "Sidebar Enrichment",
                "Choose which metadata pills appear on Inbox & Done rows.",
                palette,
                h_flex()
                    .gap(px(4.0))
                    .flex_wrap()
                    .child(enrich_row(
                        "enr-proj",
                        "Project",
                        enrichment.show_project,
                        |e| e.show_project = !e.show_project,
                    ))
                    .child(enrich_row(
                        "enr-dev",
                        "Device",
                        enrichment.show_device,
                        |e| e.show_device = !e.show_device,
                    ))
                    .child(enrich_row("enr-pr", "PR", enrichment.show_pr, |e| {
                        e.show_pr = !e.show_pr;
                    }))
                    .child(enrich_row(
                        "enr-har",
                        "Harness",
                        enrichment.show_harness,
                        |e| e.show_harness = !e.show_harness,
                    ))
                    .child(enrich_row(
                        "enr-diff",
                        "Diff stats",
                        enrichment.show_diff_stats,
                        |e| e.show_diff_stats = !e.show_diff_stats,
                    ))
                    .child(enrich_row(
                        "enr-hov",
                        "Hover overview",
                        enrichment.show_hover_overview,
                        |e| e.show_hover_overview = !e.show_hover_overview,
                    )),
            )),
        )
        .into_any_element()
}

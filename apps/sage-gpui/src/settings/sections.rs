//! Appearance section for `SettingsView`: Theme presets, Accent Color swatches,
//! Interface Font Size & Density, Chat Display, Local Device identity, and Sidebar Enrichment.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_workbench_store::{ConversationWidth, SidebarEnrichment, UiDensity, UiTheme};

use super::SettingsView;
use super::ui::{
    action_button, divider, section_header, segment_pill, segmented_bar, setting_row, status_badge,
    subcard, switch_control, toggle_chip,
};
use super::ui_metrics::accent_swatch_dot;
use crate::theme::{ACCENT_SWATCHES, DarkThemePreset, SagePalette, swatch_for_hex};

const UI_FONT_SIZES: &[u8] = &[12, 13, 14, 15, 16];
const DENSITY_OPTIONS: &[(UiDensity, &str, &str)] = &[
    (UiDensity::Compact, "Compact", "compact"),
    (UiDensity::Default, "Default", "default"),
    (UiDensity::Comfortable, "Comfortable", "comfortable"),
];
const CONV_WIDTHS: &[(ConversationWidth, &str, &str)] = &[
    (ConversationWidth::Narrow, "Narrow", "narrow"),
    (ConversationWidth::Default, "Default", "default"),
    (ConversationWidth::Wide, "Wide", "wide"),
    (ConversationWidth::Fill, "Fill", "fill"),
];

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
    let app = &view.ui_appearance;
    let active_accent_hex = if palette.is_dark {
        app.dark_theme.accent.as_str()
    } else {
        app.light_theme.accent.as_str()
    };
    let active_swatch = swatch_for_hex(active_accent_hex);
    let accent_is_default = active_swatch.is_some_and(|s| s.id == "blue");
    let accent_label = active_swatch
        .map(|s| s.label.to_owned())
        .unwrap_or_else(|| active_accent_hex.to_owned());
    let save_disabled = view.device_name_input.read(cx).value().trim().is_empty();
    let show_ctx = app.show_context_usage;
    let reduced_motion = app.reduced_motion;

    let theme_bar = segmented_bar(palette)
        .child(segment_pill(
            "theme-system",
            "System",
            None,
            active_theme == UiTheme::System,
            palette,
            cx.listener(move |this, _, win, cx| {
                this.apply_theme_preset(UiTheme::System, dark_preset, win, cx);
            }),
        ))
        .child(segment_pill(
            "theme-warm-dark",
            "Warm Dark",
            Some(IconName::Moon),
            active_theme == UiTheme::Dark && dark_preset == DarkThemePreset::Warm,
            palette,
            cx.listener(|this, _, win, cx| {
                this.apply_theme_preset(UiTheme::Dark, DarkThemePreset::Warm, win, cx);
            }),
        ))
        .child(segment_pill(
            "theme-orig-dark",
            "Original Dark",
            None,
            active_theme == UiTheme::Dark && dark_preset == DarkThemePreset::Original,
            palette,
            cx.listener(|this, _, win, cx| {
                this.apply_theme_preset(UiTheme::Dark, DarkThemePreset::Original, win, cx);
            }),
        ))
        .child(segment_pill(
            "theme-light",
            "Light",
            Some(IconName::Sun),
            active_theme == UiTheme::Light,
            palette,
            cx.listener(move |this, _, win, cx| {
                this.apply_theme_preset(UiTheme::Light, dark_preset, win, cx);
            }),
        ));

    let swatches_control =
        h_flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .child(h_flex().items_center().gap(px(7.0)).children(
                ACCENT_SWATCHES.iter().copied().map(|swatch| {
                    let selected = active_swatch.is_some_and(|s| s.id == swatch.id);
                    accent_swatch_dot(
                        "accent-swatch",
                        swatch,
                        selected,
                        24.0,
                        palette,
                        cx.listener(move |this, _, win, cx| {
                            this.select_accent_swatch(swatch, win, cx)
                        }),
                    )
                }),
            ))
            .child(status_badge(
                accent_label,
                palette.accent_surface,
                palette.accent_text,
            ))
            .when(!accent_is_default, |row| {
                row.child(action_button(
                    "accent-reset",
                    "Reset",
                    IconName::Undo,
                    false,
                    palette,
                    cx.listener(|this, _, win, cx| this.reset_accent_color(win, cx)),
                ))
            });

    let enrich_chips = [
        (
            "enr-proj",
            "Project",
            enrichment.show_project,
            (|e: &mut SidebarEnrichment| e.show_project = !e.show_project)
                as fn(&mut SidebarEnrichment),
        ),
        ("enr-dev", "Device", enrichment.show_device, |e| {
            e.show_device = !e.show_device;
        }),
        ("enr-pr", "PR", enrichment.show_pr, |e| {
            e.show_pr = !e.show_pr;
        }),
        ("enr-har", "Harness", enrichment.show_harness, |e| {
            e.show_harness = !e.show_harness;
        }),
        ("enr-diff", "Diff stats", enrichment.show_diff_stats, |e| {
            e.show_diff_stats = !e.show_diff_stats;
        }),
        (
            "enr-hov",
            "Hover overview",
            enrichment.show_hover_overview,
            |e| e.show_hover_overview = !e.show_hover_overview,
        ),
    ];

    v_flex()
        .gap_5()
        .child(section_header(
            "Appearance",
            "Theme surface, custom accent color, interface scale, device identity, and sidebar enrichment.",
            palette,
        ))
        .child(
            subcard(palette)
                .gap_3()
                .child(setting_row(
                    "Theme",
                    "Warm Dark (Linear Calm), Original Dark, crisp Light, or follow System.",
                    palette,
                    theme_bar,
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Accent Color",
                    "Applied live to active toggles, focus rings, badges, and primary actions.",
                    palette,
                    swatches_control,
                )),
        )
        .child(
            subcard(palette)
                .gap_3()
                .child(setting_row(
                    "Interface Font Size",
                    "Base typography size across panels, controls, and chat transcripts.",
                    palette,
                    segmented_bar(palette).children(UI_FONT_SIZES.iter().copied().map(|sz| {
                        segment_pill(
                            format!("ui-font-{sz}"),
                            format!("{sz}px"),
                            None,
                            app.font_size == sz,
                            palette,
                            cx.listener(move |this, _, win, cx| this.set_ui_font_size(sz, win, cx)),
                        )
                    })),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Interface Density",
                    "Adjust card and control spacing for compact scanning or relaxed reading.",
                    palette,
                    segmented_bar(palette).children(DENSITY_OPTIONS.iter().copied().map(
                        |(density, label, slug)| {
                            segment_pill(
                                format!("ui-density-{slug}"),
                                label,
                                None,
                                app.density == density,
                                palette,
                                cx.listener(move |this, _, win, cx| {
                                    this.set_ui_density(density, win, cx);
                                }),
                            )
                        },
                    )),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Conversation Width",
                    "Maximum reading column width for Agent chat transcripts.",
                    palette,
                    segmented_bar(palette).children(CONV_WIDTHS.iter().copied().map(
                        |(width, label, slug)| {
                            segment_pill(
                                format!("ui-conv-width-{slug}"),
                                label,
                                None,
                                app.conversation_width == width,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.set_conversation_width(width, cx);
                                }),
                            )
                        },
                    )),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Context & Quota Indicator",
                    "Display context window usage ring next to the composer send button.",
                    palette,
                    switch_control(
                        "ui-show-context-usage",
                        show_ctx,
                        palette,
                        cx.listener(move |this, _, _, cx| this.set_show_context_usage(!show_ctx, cx)),
                    ),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Reduce Motion",
                    "Minimize interface transitions and ambient motion effects.",
                    palette,
                    switch_control(
                        "ui-reduced-motion",
                        reduced_motion,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.set_reduced_motion(!reduced_motion, cx);
                        }),
                    ),
                )),
        )
        .child(
            subcard(palette)
                .gap_2p5()
                .child(setting_row(
                    "Local Device Name",
                    "Shown in the composer Work in footer, Overview host row, and sidebar rows.",
                    palette,
                    h_flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .items_center()
                        .child(
                            h_flex()
                                .w(px(176.0))
                                .h(px(34.0))
                                .px(px(10.0))
                                .items_center()
                                .rounded(px(8.0))
                                .bg(palette.composer)
                                .border_1()
                                .border_color(palette.hairline_strong)
                                .child(
                                    div().flex_1().min_w_0().text_size(px(13.0)).child(
                                        Input::new(&view.device_name_input)
                                            .small()
                                            .appearance(false)
                                            .bordered(false),
                                    ),
                                ),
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
                            cx.listener(|this, _, win, cx| this.reset_local_device_name(win, cx)),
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
                h_flex().gap(px(6.0)).flex_wrap().children(
                    enrich_chips.into_iter().map(|(id, label, on, toggle)| {
                        let st = view.state.clone();
                        toggle_chip(id, label, on, palette, move |_, _, cx| {
                            st.update(cx, |s, cx| {
                                let mut next = s.sidebar_enrichment;
                                toggle(&mut next);
                                s.set_sidebar_enrichment(next, cx);
                            });
                        })
                    }),
                ),
            )),
        )
        .into_any_element()
}

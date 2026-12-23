//! Appearance section for `SettingsView`: Curated first-class Themes,
//! Interface Font Size & Density, Reading Layout, Local Device identity, and thread details.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_workbench_store::{ConversationWidth, SidebarEnrichment, UiDensity};

use super::SettingsView;
use super::curated_themes::{active_curated_theme_id, render_curated_theme_grid};
use super::ui::{
    SegmentSize, action_button, card_row, card_section, divider, linear_card, section_header,
    segment_pill, segmented_bar, setting_row, switch_control,
};
use crate::theme::SagePalette;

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
    let (active_theme, dark_preset, detected_os, enrichment, show_branches, keep_in_tray) = {
        let s = view.state.read(cx);
        (
            s.theme,
            s.dark_preset,
            s.device_prefs.detected_os_name.clone(),
            s.sidebar_enrichment,
            s.sidebar_show_branches,
            s.keep_in_tray,
        )
    };
    let app = &view.ui_appearance;
    let active_curated_id =
        active_curated_theme_id(active_theme, dark_preset, &app.dark_theme.accent);
    let draft_device = view.device_name_input.read(cx).value();
    let trimmed_device = draft_device.trim();
    let saved_device = view.state.read(cx).local_device_name().trim().to_owned();
    let save_disabled = trimmed_device.is_empty() || trimmed_device == saved_device;
    let show_ctx = app.show_context_usage;
    let reduced_motion = app.reduced_motion;

    let view_cols = cx.entity().downgrade();
    let view_entity = cx.entity().downgrade();
    let theme_card = linear_card(palette).child(card_row().child(render_curated_theme_grid(
        "appearance-theme",
        active_curated_id,
        view.theme_grid_cols,
        palette,
        move |next_cols, cx| {
            let _ = view_cols.update(cx, |this, cx| {
                if this.theme_grid_cols != next_cols {
                    this.theme_grid_cols = next_cols;
                    cx.notify();
                }
            });
        },
        move |curated, win, cx| {
            let _ = view_entity.update(cx, |this, cx| {
                this.apply_curated_theme(curated, win, cx);
            });
        },
    )));

    let mut interface_card = linear_card(palette)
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
                    SegmentSize::Regular,
                    palette,
                    cx.listener(move |this, _, win, cx| this.set_ui_font_size(sz, win, cx)),
                )
            })),
        ))
        .child(divider(palette))
        .child(setting_row(
            "Interface Density",
            "Adjust card and row spacing for compact scanning or relaxed reading.",
            palette,
            segmented_bar(palette).children(DENSITY_OPTIONS.iter().copied().map(
                |(density, label, slug)| {
                    segment_pill(
                        format!("ui-density-{slug}"),
                        label,
                        None,
                        app.density == density,
                        SegmentSize::Regular,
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
                        SegmentSize::Regular,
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
            "Display the context window usage ring next to the composer send button.",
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
        ));
    if crate::platform::TargetPlatform::CURRENT.has_system_tray() {
        interface_card = interface_card
            .child(divider(palette))
            .child(setting_row(
                "Keep running in system tray",
                "Hide to the system tray when closing the window so active agents finish in the background.",
                palette,
                switch_control(
                    "ui-keep-in-tray",
                    keep_in_tray,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| {
                            s.set_keep_in_tray(!keep_in_tray, cx);
                        });
                    }),
                ),
            ));
    }

    let device_card = linear_card(palette)
        .child(setting_row(
            "Local Device Name",
            "Shown in the composer footer, Overview host row, and thread lists.",
            palette,
            h_flex()
                .flex_wrap()
                .gap(px(6.0))
                .items_center()
                .child(
                    h_flex()
                        .w(px(172.0))
                        .h(px(30.0))
                        .px(px(10.0))
                        .items_center()
                        .rounded(px(7.0))
                        .bg(if palette.is_dark {
                            palette.card
                        } else {
                            palette.window
                        })
                        .border_1()
                        .border_color(palette.hairline_strong)
                        .child(
                            div().flex_1().min_w_0().text_size(px(12.5)).child(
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
        .child(divider(palette))
        .child(
            card_row().child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(format!("Auto-detected from OS: {detected_os}")),
            ),
        );

    type EnrichmentRow = (
        &'static str,
        &'static str,
        &'static str,
        bool,
        fn(&mut SidebarEnrichment),
    );
    let enrich_rows: [EnrichmentRow; 6] = [
        (
            "enr-proj",
            "Project",
            "Show the project name in Threads, Recents, and Peek.",
            enrichment.show_project,
            |e| e.show_project = !e.show_project,
        ),
        (
            "enr-dev",
            "Device",
            "Show the computer name in Threads, Recents, and Peek.",
            enrichment.show_device,
            |e| e.show_device = !e.show_device,
        ),
        (
            "enr-pr",
            "Pull Request",
            "Show linked GitHub pull requests in Peek.",
            enrichment.show_pr,
            |e| e.show_pr = !e.show_pr,
        ),
        (
            "enr-har",
            "Harness",
            "Show the coding agent icon in Threads, Recents, and Peek.",
            enrichment.show_harness,
            |e| e.show_harness = !e.show_harness,
        ),
        (
            "enr-diff",
            "Diff Stats",
            "Show added and removed line counts in Peek.",
            enrichment.show_diff_stats,
            |e| e.show_diff_stats = !e.show_diff_stats,
        ),
        (
            "enr-hov",
            "Hover Overview",
            "Show a concise summary preview when hovering a sidebar chat.",
            enrichment.show_hover_overview,
            |e| e.show_hover_overview = !e.show_hover_overview,
        ),
    ];

    let mut enrich_card = linear_card(palette);
    for (idx, (id, label, desc, on, toggle)) in enrich_rows.into_iter().enumerate() {
        if idx > 0 {
            enrich_card = enrich_card.child(divider(palette));
        }
        let st = view.state.clone();
        enrich_card = enrich_card.child(setting_row(
            label,
            desc,
            palette,
            switch_control(id, on, palette, move |_, _, cx| {
                st.update(cx, |s, cx| {
                    let mut next = s.sidebar_enrichment;
                    toggle(&mut next);
                    s.set_sidebar_enrichment(next, cx);
                });
            }),
        ));
    }

    let branch_state = view.state.clone();
    enrich_card = enrich_card.child(divider(palette)).child(setting_row(
        "Branch",
        "Show the project's Git branch in Peek.",
        palette,
        switch_control("enr-branch", show_branches, palette, move |_, _, cx| {
            branch_state.update(cx, |s, cx| s.set_show_branches(!show_branches, cx));
        }),
    ));

    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Appearance",
            "Theme, text size, reading width, device name, and thread details.",
            palette,
        ))
        .child(card_section(
            "Theme",
            Some("Choose a color theme for light, dark, or system mode."),
            theme_card,
            palette,
        ))
        .child(card_section(
            "Interface & Reading",
            Some("Typography scale, spacing density, and Agent chat ergonomics."),
            interface_card,
            palette,
        ))
        .child(card_section(
            "Local Device",
            Some("Identify this workstation in footers, Overview, and thread lists."),
            device_card,
            palette,
        ))
        .child(card_section(
            "Thread Details",
            Some("Choose what Threads, Recents, and Peek show about each thread."),
            enrich_card,
            palette,
        ))
        .into_any_element()
}

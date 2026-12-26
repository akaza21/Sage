//! Appearance section for `SettingsView`: Curated first-class Themes,
//! Interface Font Size & Density, Reading Layout, Local Device identity, and thread details.

use gpui::{Context, Div, IntoElement as _, ParentElement, Styled, px};
use gpui_component::IconName;
use gpui_component::input::Input;
use sage_workbench_store::{ConversationWidth, SidebarEnrichment, UiAppearance, UiDensity};

use super::SettingsView;
use super::curated_themes::{active_curated_theme_id, render_curated_theme_grid};
use super::rows::{buttons, choice_row, input_well, muted_text, page, rows_section, switch_row};
use super::ui::{action_button, card_row, card_section, linear_card, setting_row};
use crate::theme::SagePalette;

const UI_FONT_SIZES: [u8; 5] = [12, 13, 14, 15, 16];
const DENSITIES: [(&str, &str, UiDensity); 3] = [
    ("ui-density-compact", "Compact", UiDensity::Compact),
    ("ui-density-default", "Default", UiDensity::Default),
    (
        "ui-density-comfortable",
        "Comfortable",
        UiDensity::Comfortable,
    ),
];
const CONVERSATION_WIDTHS: [(&str, &str, ConversationWidth); 4] = [
    ("ui-conv-width-narrow", "Narrow", ConversationWidth::Narrow),
    (
        "ui-conv-width-default",
        "Default",
        ConversationWidth::Default,
    ),
    ("ui-conv-width-wide", "Wide", ConversationWidth::Wide),
    ("ui-conv-width-fill", "Fill", ConversationWidth::Fill),
];

pub(super) fn render_appearance(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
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

    let themes = render_curated_theme_grid(
        "appearance-theme",
        active_curated_id,
        view.theme_grid_cols,
        palette,
        cx,
        |this, columns| this.theme_grid_cols = columns,
        SettingsView::apply_curated_theme,
    );

    let appearance_switch = |id, title, detail, on, toggle: fn(&mut UiAppearance)| {
        let on_click = cx.listener(
            move |this: &mut SettingsView, _: &gpui::ClickEvent, win, cx| {
                this.mutate_appearance(win, cx, toggle);
            },
        );
        switch_row(id, title, detail, on, palette, on_click)
    };
    let mut interface_rows = vec![
        choice_row(
            "Interface Font Size",
            "Base typography size across panels, controls, and chat transcripts.",
            UI_FONT_SIZES.map(|size| (format!("ui-font-{size}"), format!("{size}px"), size)),
            &app.font_size,
            palette,
            cx,
            |this, size, win, cx| this.mutate_appearance(win, cx, |app| app.font_size = size),
        ),
        choice_row(
            "Interface Density",
            "Adjust card and row spacing for compact scanning or relaxed reading.",
            DENSITIES,
            &app.density,
            palette,
            cx,
            |this, density, win, cx| this.mutate_appearance(win, cx, |app| app.density = density),
        ),
        choice_row(
            "Conversation Width",
            "Maximum reading column width for Agent chat transcripts.",
            CONVERSATION_WIDTHS,
            &app.conversation_width,
            palette,
            cx,
            |this, width, win, cx| {
                this.mutate_appearance(win, cx, |app| app.conversation_width = width);
            },
        ),
        appearance_switch(
            "ui-show-context-usage",
            "Context & Quota Indicator",
            "Display the context window usage ring next to the composer send button.",
            app.show_context_usage,
            |app| app.show_context_usage = !app.show_context_usage,
        ),
        appearance_switch(
            "ui-reduced-motion",
            "Reduce Motion",
            "Minimize interface transitions and ambient motion effects.",
            app.reduced_motion,
            |app| app.reduced_motion = !app.reduced_motion,
        ),
    ];
    if crate::platform::TargetPlatform::CURRENT.has_system_tray() {
        interface_rows.push(switch_row(
            "ui-keep-in-tray",
            "Keep running in system tray",
            "Hide to the system tray when closing the window so active agents finish in the background.",
            keep_in_tray,
            palette,
            cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| s.set_keep_in_tray(!keep_in_tray, cx));
            }),
        ));
    }

    let name = Input::new(&view.device_name_input);
    let name = input_well(name, palette.well(), palette).w(px(172.0));
    let save = action_button(
        "dev-name-save",
        "Save",
        IconName::Check,
        save_disabled,
        palette,
        cx.listener(|this, _, _, cx| this.save_local_device_name(cx)),
    );
    let reset = action_button(
        "dev-name-reset",
        "Reset",
        IconName::Undo,
        false,
        palette,
        cx.listener(|this, _, win, cx| this.reset_local_device_name(win, cx)),
    );
    let device_rows = [
        setting_row(
            "Local Device Name",
            "Shown in the composer footer, Overview host row, and thread lists.",
            palette,
            buttons([
                name.into_any_element(),
                save.into_any_element(),
                reset.into_any_element(),
            ]),
        ),
        card_row().child(muted_text(
            px(12.0),
            format!("Auto-detected from OS: {detected_os}"),
            palette,
        )),
    ];

    let detail_switch = |id, title, detail, on, toggle: fn(&mut SidebarEnrichment)| {
        let state = view.state.clone();
        switch_row(id, title, detail, on, palette, move |_, _, cx| {
            state.update(cx, |s, cx| {
                let mut next = s.sidebar_enrichment;
                toggle(&mut next);
                s.set_sidebar_enrichment(next, cx);
            });
        })
    };
    let branch_state = view.state.clone();
    let detail_rows = [
        detail_switch(
            "enr-proj",
            "Project",
            "Show the project name in Threads, Recents, and Peek.",
            enrichment.show_project,
            |e| e.show_project = !e.show_project,
        ),
        detail_switch(
            "enr-dev",
            "Device",
            "Show the computer name in Threads, Recents, and Peek.",
            enrichment.show_device,
            |e| e.show_device = !e.show_device,
        ),
        detail_switch(
            "enr-pr",
            "Pull Request",
            "Show linked GitHub pull requests in Peek.",
            enrichment.show_pr,
            |e| e.show_pr = !e.show_pr,
        ),
        detail_switch(
            "enr-har",
            "Harness",
            "Show the coding agent icon in Threads, Recents, and Peek.",
            enrichment.show_harness,
            |e| e.show_harness = !e.show_harness,
        ),
        detail_switch(
            "enr-diff",
            "Diff Stats",
            "Show added and removed line counts in Peek.",
            enrichment.show_diff_stats,
            |e| e.show_diff_stats = !e.show_diff_stats,
        ),
        detail_switch(
            "enr-hov",
            "Hover Overview",
            "Show a concise summary preview when hovering a sidebar chat.",
            enrichment.show_hover_overview,
            |e| e.show_hover_overview = !e.show_hover_overview,
        ),
        switch_row(
            "enr-branch",
            "Branch",
            "Show the project's Git branch in Peek.",
            show_branches,
            palette,
            move |_, _, cx| {
                branch_state.update(cx, |s, cx| s.set_show_branches(!show_branches, cx));
            },
        ),
    ];

    page(
        "Appearance",
        "Theme, text size, reading width, device name, and thread details.",
        palette,
    )
    .child(card_section(
        "Theme",
        Some("Choose a color theme for light, dark, or system mode."),
        linear_card(palette).child(card_row().child(themes)),
        palette,
    ))
    .child(rows_section(
        "Interface & Reading",
        "Typography scale, spacing density, and Agent chat ergonomics.",
        interface_rows,
        palette,
    ))
    .child(rows_section(
        "Local Device",
        "Identify this workstation in footers, Overview, and thread lists.",
        device_rows,
        palette,
    ))
    .child(rows_section(
        "Thread Details",
        "Choose what Threads, Recents, and Peek show about each thread.",
        detail_rows,
        palette,
    ))
}

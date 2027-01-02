//! Appearance section for `SettingsView`: Curated first-class Themes,
//! Interface Font Size & Density, Reading Layout, this computer's name, and thread details.

use gpui::{
    AnyElement, Context, Div, Entity, IntoElement as _, ParentElement, Styled, prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, h_flex};
use sage_workbench_store::{
    ConversationWidth, EditorValue, SidebarEnrichment, UiAppearance, UiDensity,
};

use super::SettingsView;
use super::curated_themes::{active_curated_theme_id, render_curated_theme_grid};
use super::editor_choices::LSP_MODES;
use super::rows::{
    buttons, choice_row, input_well, muted_text, page, rows_section, switch_row, zoom_scale_row,
};
use super::ui::{
    SegmentSize, action_button, card_row, card_section, divider, linear_card, segment_pill,
    segmented_bar, setting_row, subtle_action_button,
};
use sage_gpui_core::theme::{SagePalette, ui_px};

pub(super) fn render_lsp_cmd_row(
    cmd: String,
    pal: SagePalette,
    mono: &gpui::SharedString,
    state: &Entity<sage_gpui_core::state::WorkbenchState>,
) -> AnyElement {
    let (st, text) = (state.clone(), cmd.clone());
    let lbl = gpui::div()
        .flex_1()
        .min_w_0()
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(5.0))
        .bg(pal.well())
        .text_size(ui_px(11.5))
        .font_family(mono.clone())
        .text_color(pal.text_secondary)
        .truncate()
        .child(cmd);
    let copy = action_button(
        "lsp-copy-cmd",
        "Copy",
        IconName::Copy,
        false,
        pal,
        move |_, _, cx| {
            sage_gpui_core::ui::copy_and_toast(&st, text.clone(), "Copied install command", cx)
        },
    );
    h_flex()
        .gap(px(8.0))
        .justify_between()
        .child(lbl)
        .child(copy)
        .into_any_element()
}

pub(super) fn render_lsp_mode_card(
    state: &Entity<sage_gpui_core::state::WorkbenchState>,
    ws_layer: bool,
    palette: SagePalette,
    on_layer: impl Fn(bool, &mut Context<SettingsView>) + Copy + 'static,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    macro_rules! seg {
        ($id:expr, $l:expr, $on:expr, $f:expr) => {
            segment_pill($id, $l, None, $on, SegmentSize::Regular, palette, $f)
        };
    }
    let st = state.read(cx);
    let has_p = st.active_repo_project().is_some();
    let map = if ws_layer && has_p {
        &st.editor_settings
    } else {
        &st.editor_setting_layers.user
    };
    let mode = match map.get("editor.lsp.mode") {
        Some(EditorValue::Text(v)) => *v,
        _ => "onDemand",
    };
    let over = st
        .editor_setting_layers
        .project
        .contains_key("editor.lsp.mode");
    let lay_u = cx.listener(move |_, _, _, cx| on_layer(false, cx));
    let lay_p = cx.listener(move |_, _, _, cx| on_layer(true, cx));
    let layers = segmented_bar(palette)
        .child(seg!("lsp-layer-user", "User", !ws_layer || !has_p, lay_u))
        .when(has_p, |b| {
            b.child(seg!("lsp-layer-project", "Project", ws_layer, lay_p))
        });
    let modes = segmented_bar(palette).children(LSP_MODES.map(|(id, l, v)| {
        let pick = cx.listener(move |t, _, _, cx| {
            t.state.update(cx, |s, cx| {
                let j = serde_json::Value::String(v.into());
                if ws_layer && s.active_repo_project().is_some() {
                    s.save_project_editor_setting("editor.lsp.mode", Some(&j), cx);
                } else {
                    s.save_user_editor_setting("editor.lsp.mode", j, cx);
                }
            });
            cx.notify();
        });
        seg!(id, l, mode == v, pick)
    }));
    let card = linear_card(palette)
        .child(setting_row(
            "Scope",
            "Apply globally or to this project.",
            palette,
            layers,
        ))
        .child(divider(palette))
        .child(setting_row(
            "Activation Mode",
            "On demand stays at 0 B idle until you start a server or opt in a build-running linter; Auto starts on open.",
            palette,
            modes,
        ))
        .when(ws_layer && over, |c| {
            let rst = subtle_action_button(
                "lsp-mode-reset",
                "Follow User Setting",
                palette,
                cx.listener(|t, _, _, cx| {
                    t.state.update(cx, |s, cx| {
                        s.save_project_editor_setting("editor.lsp.mode", None, cx)
                    });
                    cx.notify();
                }),
            );
            c.child(divider(palette)).child(
                card_row().child(
                    h_flex()
                        .justify_between()
                        .child(muted_text(
                            px(12.0),
                            "Project overrides user LSP mode.",
                            palette,
                        ))
                        .child(rst),
                ),
            )
        });
    card_section(
        "Language Server Policy",
        Some("Control when native servers and linters run."),
        card,
        palette,
    )
    .into_any_element()
}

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
    let draft = view.device_name_input.read(cx).value();
    let trimmed = draft.trim();
    let save_disabled =
        trimmed.is_empty() || trimmed == view.state.read(cx).local_device_name().trim();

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
        zoom_scale_row(sage_gpui_core::theme::active_ui_zoom_pct(), palette, cx),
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
            "Display the context window usage ring beside the model button of the message box.",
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
    if sage_gpui_core::platform::TargetPlatform::CURRENT.has_system_tray() {
        interface_rows.push(switch_row(
            "ui-keep-in-tray",
            "Keep running in system tray",
            "Hide idle windows to the system tray on close instead of quitting. Windows with active agents always stay in the tray until their turns finish.",
            keep_in_tray,
            palette,
            cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| s.set_keep_in_tray(!keep_in_tray, cx));
            }),
        ));
    }

    let name =
        input_well(Input::new(&view.device_name_input), palette.well(), palette).w(px(172.0));
    let save = action_button(
        "dev-name-save",
        "Save",
        IconName::Check,
        save_disabled,
        palette,
        cx.listener(|t, _, _, cx| t.save_local_device_name(cx)),
    );
    let reset = action_button(
        "dev-name-reset",
        "Reset",
        IconName::Undo2,
        false,
        palette,
        cx.listener(|t, _, w, cx| t.reset_local_device_name(w, cx)),
    );
    let device_rows = [
        setting_row(
            "Device Name",
            "Shown in the composer footer, Overview, and thread lists.",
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

    let dsw = |id, title, detail, on, toggle: fn(&mut SidebarEnrichment)| {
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
        dsw(
            "enr-proj",
            "Project",
            "Show the project name in Threads, Recents, and Peek.",
            enrichment.show_project,
            |e| e.show_project = !e.show_project,
        ),
        dsw(
            "enr-dev",
            "Host",
            "Show the host name in Threads, Recents, and Peek.",
            enrichment.show_device,
            |e| e.show_device = !e.show_device,
        ),
        dsw(
            "enr-pr",
            "Pull Request",
            "Show linked GitHub pull requests in Peek.",
            enrichment.show_pr,
            |e| e.show_pr = !e.show_pr,
        ),
        dsw(
            "enr-har",
            "Harness",
            "Show the coding agent icon in Threads, Recents, and Peek.",
            enrichment.show_harness,
            |e| e.show_harness = !e.show_harness,
        ),
        dsw(
            "enr-diff",
            "Diff Stats",
            "Show added and removed line counts in Peek.",
            enrichment.show_diff_stats,
            |e| e.show_diff_stats = !e.show_diff_stats,
        ),
        dsw(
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
        "This Device",
        "How this device is called in Sage.",
        device_rows,
        palette,
    ))
    .child(super::updates_view::render_updates_card(view, palette, cx))
    .child(rows_section(
        "Thread Details",
        "Choose what Threads, Recents, and Peek show about each thread.",
        detail_rows,
        palette,
    ))
}

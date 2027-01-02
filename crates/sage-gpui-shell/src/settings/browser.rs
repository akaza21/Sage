//! Calm grouped Browser settings page:
//! Address bar (3 visual Search Engine brand tiles + Show full URLs with example preview),
//! Downloads, Pinned web apps, and Privacy (`Browsing data` -> `Review…` progressive disclosure).

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_workbench_store::{BrowserPreferences, SearchEngine};

use super::SettingsView;
use super::browser_data::render_browser_privacy_section;
use super::browser_downloads::render_browser_downloads_section;
use super::browser_ops::{render_pinned_app_row, two_line_skeleton_row};
use super::rows::{count_badge, muted_text, note_row, row_title, rows_card, section_with_right};
use super::ui::{
    card_row, card_section, divider, icon_action_button, linear_card, page_header_with_actions,
    switch_control,
};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::theme_icons::search_engine_brand_icon;
use sage_gpui_core::ui::{KeyboardStop as _, tinted_icon};

pub(super) fn render_browser(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let mono = cx.theme().mono_font_family.clone();
    let active_project = view.state.read(cx).active_project.as_ref();
    let active_project_id = active_project.map(|project| project.id.clone());
    let scope_note = match active_project {
        Some(project) => format!("Pinned apps for {} and all workspaces.", project.name),
        None => "Showing apps pinned across all workspaces.".to_owned(),
    };

    let address_card = render_address_bar_card(view, palette, &mono, cx);

    let pinned_show_skeleton = view.pinned_apps_loading
        && view.pinned_apps.is_empty()
        && view.browser_data.pinned_delay.phase() != sage_gpui_core::loading::DelayedPhase::Hidden;
    let mut pinned_rows = Vec::new();
    if pinned_show_skeleton {
        pinned_rows.push(two_line_skeleton_row(
            "settings-pinned-sk",
            220.0,
            170.0,
            &palette,
            view.was_visible,
        ));
    }
    if !view.pinned_apps_loading && view.pinned_apps.is_empty() {
        pinned_rows.push(note_row(
            "No pinned web apps yet. Pin a site from the in-app Browser menu in Agent mode.",
            palette,
        ));
    }
    let project_id = active_project_id.as_deref();
    pinned_rows.extend(
        view.pinned_apps.iter().enumerate().map(|(idx, app)| {
            render_pinned_app_row(view, app, idx, project_id, palette, &mono, cx)
        }),
    );

    v_flex()
        .gap(px(24.0))
        .child(page_header_with_actions(
            "Browser",
            "Address bar, downloads, pinned web apps, and browsing data.",
            palette,
            icon_action_button(
                "refresh-pinned-apps",
                IconName::RefreshCw,
                "Refresh pinned web apps",
                view.pinned_apps_loading,
                palette,
                cx.listener(|this, _, _, cx| this.refresh_pinned_apps(cx)),
            ),
        ))
        .child(address_card)
        .child(render_browser_downloads_section(view, palette, &mono, cx))
        .child(section_with_right(
            "Pinned web apps",
            scope_note,
            count_badge(format!("{} saved", view.pinned_apps.len()), palette),
            rows_card(pinned_rows, palette),
            palette,
        ))
        .child(render_browser_privacy_section(view, palette, &mono, cx))
}

fn render_address_bar_card(
    view: &SettingsView,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let show_full_url = view.browser_prefs.show_full_url;
    let active_engine = view.browser_prefs.search_engine;
    let tiles = SearchEngine::ALL.map(|engine| {
        let selected = engine == active_engine;
        let id = format!("browser-engine-{}", engine.as_str());
        let selector = id.clone();
        h_flex()
            .id(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .flex_1()
            .min_w(px(140.0))
            .px(px(12.0))
            .py(px(11.0))
            .gap(px(10.0))
            .items_center()
            .justify_between()
            .rounded(px(9.0))
            .border_1()
            .cursor_pointer()
            .choice_stop(engine.label(), selected, &palette)
            .when(selected, |el| {
                el.bg(palette.accent_surface.opacity(0.65))
                    .border_color(palette.accent)
            })
            .when(!selected, |el| {
                el.bg(palette.well())
                    .border_color(palette.hairline)
                    .hover(move |s| {
                        s.bg(palette.row_hover)
                            .border_color(palette.hairline_strong)
                    })
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.update_browser_prefs(|p| p.search_engine = engine, cx);
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(9.0))
                    .min_w_0()
                    .child(search_engine_brand_icon(
                        engine.as_str(),
                        18.0,
                        palette.is_dark,
                    ))
                    .child(
                        row_title(engine.label(), palette)
                            .text_size(ui_px(12.5))
                            .truncate(),
                    ),
            )
            .when(selected, |el| {
                el.child(
                    div()
                        .size(px(16.0))
                        .rounded_full()
                        .bg(palette.accent)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(tinted_icon(IconName::Check, 10.0, palette.on_accent())),
                )
            })
    });

    let example_url = if show_full_url {
        "https://docs.example.test/guides/start"
    } else {
        "docs.example.test"
    };
    let full_url_row = card_row()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_4()
        .gap_y_2()
        .child(
            v_flex()
                .flex_1()
                .flex_basis(px(220.0))
                .min_w_0()
                .gap(px(3.0))
                .child(row_title("Show full URLs", palette))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .items_center()
                        .child(muted_text(
                            px(12.0),
                            "Display the full scheme and path in the address bar.",
                            palette,
                        ))
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(palette.well())
                                .border_1()
                                .border_color(palette.hairline)
                                .font_family(mono.clone())
                                .text_size(ui_px(11.0))
                                .text_color(palette.text_muted)
                                .child(example_url),
                        ),
                ),
        )
        .child(switch_control(
            "browser-show-full-url",
            "Show full URLs",
            show_full_url,
            palette,
            cx.listener(move |this, _, _, cx| {
                this.update_browser_prefs(|p| p.show_full_url = !show_full_url, cx);
            }),
        ));

    let card = linear_card(palette)
        .child(
            card_row()
                .gap(px(10.0))
                .child(
                    v_flex()
                        .gap(px(2.0))
                        .child(row_title("Search engine", palette))
                        .child(muted_text(
                            px(12.0),
                            "Used when typing search queries into the browser address bar.",
                            palette,
                        )),
                )
                .child(h_flex().w_full().flex_wrap().gap(px(8.0)).children(tiles)),
        )
        .child(divider(palette))
        .child(full_url_row);

    card_section("Address bar", None, card, palette)
}

impl SettingsView {
    pub(super) fn update_browser_prefs(
        &mut self,
        f: impl FnOnce(&mut BrowserPreferences),
        cx: &mut Context<Self>,
    ) {
        let mut next = self.browser_prefs.clone();
        f(&mut next);
        let saved = self.settings(cx).set_browser_preferences(next);
        self.keep_saved("browser setting", saved, cx, |this, saved, cx| {
            sage_gpui_core::browser::sync_download_preferences(&saved);
            this.browser_prefs = saved.clone();
            this.state.update(cx, |s, cx| {
                s.browser_prefs = saved;
                cx.notify();
            });
        });
    }
}

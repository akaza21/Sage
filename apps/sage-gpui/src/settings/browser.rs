//! Browser & Preview section for `SettingsView`: persisted browser preferences
//! and pinned web apps list with inline Edit controls in Linear card grammar.

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use sage_workbench_store::{
    BrowserPreferences, PinnedAppAccess, PinnedAppRecord, PinnedAppScope, SearchEngine,
};

use super::SettingsView;
use super::browser_data::render_browser_privacy_section;
use super::browser_downloads::render_browser_downloads_section;
use super::browser_history::render_browser_history_section;
use super::browser_ops::{render_delete_controls, render_pinned_app_editor, two_line_skeleton_row};
use super::rows::{
    count_badge, muted_text, note_row, row_title, rows_card, section_with_right, switch_row,
};
use super::ui::{
    action_button, card_row, card_section, icon_action_button, page_header_with_actions,
    setting_row, status_badge,
};
use crate::theme::SagePalette;

pub(super) fn render_browser(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let mono = cx.theme().mono_font_family.clone();
    let (active_project_id, project_name) = {
        let s = view.state.read(cx);
        (
            s.active_project.as_ref().map(|p| p.id.clone()),
            s.active_project.as_ref().map(|p| p.name.clone()),
        )
    };
    let scope_note = match project_name {
        Some(name) => format!("Showing global pinned apps and apps pinned to {name}."),
        None => "Showing global pinned apps (no active project selected).".to_owned(),
    };
    let show_full_url = view.browser_prefs.show_full_url;
    let search_engine = view.browser_prefs.search_engine;

    let mut engine_chips = h_flex().items_center().gap(px(4.0));
    for eng in SearchEngine::ALL {
        let eid = eng.as_str();
        engine_chips = engine_chips.child(
            div()
                .debug_selector(move || format!("browser-engine-{eid}"))
                .child(crate::popover::filter_chip(
                    SharedString::from(format!("browser-engine-{eid}")),
                    eng.label(),
                    search_engine == eng,
                    true,
                    &palette,
                    cx.listener(move |this, _, _, cx| {
                        this.update_browser_prefs(|p| p.search_engine = eng, cx);
                    }),
                )),
        );
    }

    let prefs_rows = [
        switch_row(
            "browser-show-full-url",
            "Show Full URL",
            "Display scheme and full path instead of shortened hostname in Browser.",
            show_full_url,
            palette,
            cx.listener(move |this, _, _, cx| {
                this.update_browser_prefs(|p| p.show_full_url = !show_full_url, cx);
            }),
        ),
        setting_row(
            "Search Engine",
            "Engine used when typing search terms into the browser address bar.",
            palette,
            engine_chips,
        ),
    ];

    let pinned_show_skeleton = view.pinned_apps_loading
        && view.pinned_apps.is_empty()
        && view.browser_data.pinned_delay.phase() != crate::loading::DelayedPhase::Hidden;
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
            "No pinned web apps saved for this project yet. Pin a URL from \
             the Browser menu in Agent mode.",
            palette,
        ));
    }
    for (idx, app) in view.pinned_apps.iter().enumerate() {
        let flags = PinnedRowFlags {
            idx,
            confirming: view.confirm_delete_pinned.as_deref() == Some(app.id.as_str()),
            editing: view.editing_pinned_app_id.as_deref() == Some(app.id.as_str()),
            active_project_id: active_project_id.as_deref(),
            loading: view.pinned_apps_loading,
        };
        pinned_rows.push(render_pinned_app_row(app, flags, palette, &mono, cx));
    }

    v_flex()
        .gap(px(24.0))
        .child(page_header_with_actions(
            "Browser",
            "Address display, search engine, downloads, browsing data, and pinned web apps.",
            palette,
            icon_action_button(
                "refresh-pinned-apps",
                IconName::RefreshCw,
                "Refresh pinned web apps",
                view.pinned_apps_loading,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.refresh_pinned_apps(cx);
                }),
            ),
        ))
        .child(card_section(
            "Address Bar & Search",
            Some("Control URL display and default search engine in browser tabs."),
            rows_card(prefs_rows, palette),
            palette,
        ))
        .child(render_browser_downloads_section(view, palette, &mono, cx))
        .child(render_browser_privacy_section(view, palette, cx))
        .child(render_browser_history_section(view, palette, &mono, cx))
        .child(section_with_right(
            "Pinned Web Apps",
            scope_note,
            count_badge(format!("{} saved", view.pinned_apps.len()), palette),
            rows_card(pinned_rows, palette),
            palette,
        ))
}

struct PinnedRowFlags<'a> {
    idx: usize,
    confirming: bool,
    editing: bool,
    active_project_id: Option<&'a str>,
    loading: bool,
}

fn render_pinned_app_row(
    app: &PinnedAppRecord,
    flags: PinnedRowFlags<'_>,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let PinnedRowFlags {
        idx,
        confirming,
        editing,
        active_project_id,
        loading,
    } = flags;
    let app_id = app.id.clone();
    let edit_id = app.id.clone();
    let monogram = app
        .icon_value
        .clone()
        .filter(|val| !val.is_empty() && !val.starts_with("data:"))
        .unwrap_or_else(|| {
            app.title
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "A".to_owned())
        });
    let scope_label = match app.scope {
        PinnedAppScope::Global => "Global",
        PinnedAppScope::Project => "Project",
    };
    let access_label = match app.agent_access {
        PinnedAppAccess::Off => "Agent off",
        PinnedAppAccess::ReadOnly => "Read-only",
        PinnedAppAccess::Interactive => "Interactive",
    };

    card_row()
        .gap(px(10.0))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(10.0))
                        .flex_1()
                        .min_w(px(200.0))
                        .child(
                            div()
                                .size(px(26.0))
                                .rounded_full()
                                .bg(palette.row_selected)
                                .border_1()
                                .border_color(palette.hairline_strong)
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .child(monogram),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.5))
                                .child(row_title(app.title.clone(), palette).truncate())
                                .child(
                                    muted_text(px(11.5), app.url.clone(), palette)
                                        .font_family(mono.clone())
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(count_badge(scope_label, palette))
                        .child(status_badge(access_label, palette.card, palette.text_muted))
                        .when(app.keep_alive, |row| {
                            row.child(status_badge(
                                "Keep alive",
                                palette.accent_surface,
                                palette.accent_text,
                            ))
                        })
                        .child(action_button(
                            format!("edit-pinned-app-{idx}"),
                            if editing { "Done" } else { "Edit" },
                            IconName::Settings2,
                            loading,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                if this.editing_pinned_app_id.as_deref() == Some(edit_id.as_str()) {
                                    this.editing_pinned_app_id = None;
                                } else {
                                    this.editing_pinned_app_id = Some(edit_id.clone());
                                }
                                cx.notify();
                            }),
                        ))
                        .child(render_delete_controls(
                            app_id, idx, confirming, loading, palette, cx,
                        )),
                ),
        )
        .when(editing, |el| {
            el.child(render_pinned_app_editor(
                app,
                idx,
                active_project_id,
                palette,
                cx,
            ))
        })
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
            crate::browser::sync_download_preferences(&saved);
            this.browser_prefs = saved.clone();
            this.state.update(cx, |s, cx| {
                s.browser_prefs = saved;
                cx.notify();
            });
        });
    }
}

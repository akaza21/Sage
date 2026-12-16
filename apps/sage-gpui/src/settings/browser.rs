//! Browser & Preview section for `SettingsView`: persisted browser preferences
//! and pinned web apps list with inline Edit controls in Linear card grammar.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div,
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
use super::browser_ops::{
    render_delete_controls, render_pinned_app_editor, render_preview_runtime_card,
};
use super::ui::{
    action_button, card_row, card_section, divider, icon_action_button, linear_card,
    page_header_with_actions, setting_row, status_badge, subsection_header_with_right,
    switch_control,
};
use crate::theme::SagePalette;

pub(super) fn render_browser(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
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
    let dev_mode = view.browser_dev_mode;

    let mut engine_chips = h_flex().items_center().gap(px(4.0));
    for eng in SearchEngine::ALL {
        engine_chips = engine_chips.child(crate::popover::filter_chip(
            SharedString::from(format!("browser-engine-{}", eng.as_str())),
            eng.label(),
            search_engine == eng,
            true,
            &palette,
            cx.listener(move |this, _, _, cx| this.set_search_engine(eng, cx)),
        ));
    }

    let prefs_card = linear_card(palette)
        .child(setting_row(
            "Show Full URL",
            "Display scheme and full path instead of shortened hostname in Browser.",
            palette,
            switch_control(
                "browser-show-full-url",
                show_full_url,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.set_show_full_url(!show_full_url, cx);
                }),
            ),
        ))
        .child(divider(palette))
        .child(setting_row(
            "Search Engine",
            "Engine used when typing search terms into the browser address bar.",
            palette,
            engine_chips,
        ))
        .child(divider(palette))
        .child(setting_row(
            "Developer Mode (CDP Access)",
            "Allow bounded Chrome DevTools Protocol inspection during Preview sessions. Scripts run in page context and can read non-HttpOnly cookies.",
            palette,
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(status_badge(
                    "Elevated risk",
                    palette.danger_surface,
                    palette.danger,
                ))
                .child(switch_control(
                    "browser-dev-mode",
                    dev_mode,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.set_browser_developer_mode(!dev_mode, cx);
                    }),
                )),
        ));

    let pinned_show_skeleton = view.pinned_apps_loading
        && view.pinned_apps.is_empty()
        && view.browser_data.pinned_loading_started.is_some_and(|t| {
            crate::loading::DelayedStatus::phase(t.elapsed())
                != crate::loading::DelayedPhase::Hidden
        });
    let mut pinned_card = linear_card(palette)
        .when(pinned_show_skeleton, |el| {
            el.child(
                card_row().child(
                    v_flex()
                        .gap(px(8.0))
                        .child(crate::loading::render_skeleton(
                            "settings-pinned-sk-1",
                            px(220.0),
                            px(14.0),
                            px(4.0),
                            &palette,
                            view.was_visible,
                        ))
                        .child(crate::loading::render_skeleton(
                            "settings-pinned-sk-2",
                            px(170.0),
                            px(12.0),
                            px(4.0),
                            &palette,
                            view.was_visible,
                        )),
                ),
            )
        })
        .when(
            !view.pinned_apps_loading && view.pinned_apps.is_empty(),
            |el| {
                el.child(
                    card_row().child(
                        div()
                            .text_size(px(12.5))
                            .text_color(palette.text_muted)
                            .child(
                                "No pinned web apps saved for this project yet. Pin a URL from \
                                 the Preview pane in Agent mode.",
                            ),
                    ),
                )
            },
        );

    for (idx, app) in view.pinned_apps.iter().enumerate() {
        if idx > 0 {
            pinned_card = pinned_card.child(divider(palette));
        }
        let confirming = view.confirm_delete_pinned.as_deref() == Some(app.id.as_str());
        let editing = view.editing_pinned_app_id.as_deref() == Some(app.id.as_str());
        pinned_card = pinned_card.child(render_pinned_app_row(
            app,
            PinnedRowFlags {
                idx,
                confirming,
                editing,
                active_project_id: active_project_id.as_deref(),
                loading: view.pinned_apps_loading,
            },
            palette,
            &mono,
            cx,
        ));
    }

    v_flex()
        .gap(px(24.0))
        .child(page_header_with_actions(
            "Browser & Preview",
            "Address display, pinned web app permissions, CDP access, and lazy Preview runtime.",
            palette,
            icon_action_button(
                "refresh-pinned-apps",
                IconName::RefreshCw,
                view.pinned_apps_loading,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.refresh_pinned_apps(cx);
                }),
            ),
        ))
        .child(card_section(
            "Preview Preferences",
            Some("Control URL bar display and opt-in DevTools inspection."),
            prefs_card,
            palette,
        ))
        .child(render_browser_downloads_section(view, palette, &mono, cx))
        .child(render_browser_privacy_section(view, palette, cx))
        .child(render_browser_history_section(view, palette, &mono, cx))
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(10.0))
                .child(subsection_header_with_right(
                    "Pinned Web Apps",
                    Some(scope_note.into()),
                    status_badge(
                        format!("{} saved", view.pinned_apps.len()),
                        palette.row_selected,
                        palette.text_secondary,
                    ),
                    palette,
                ))
                .child(pinned_card),
        )
        .child(render_preview_runtime_card(palette, &mono, cx))
        .into_any_element()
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
) -> AnyElement {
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
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_medium()
                                        .text_color(palette.text_primary)
                                        .truncate()
                                        .child(app.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_family(mono.clone())
                                        .text_color(palette.text_muted)
                                        .truncate()
                                        .child(app.url.clone()),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(status_badge(
                            scope_label,
                            palette.row_selected,
                            palette.text_secondary,
                        ))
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
        .into_any_element()
}

impl SettingsView {
    pub(super) fn set_show_full_url(&mut self, show_full_url: bool, cx: &mut Context<Self>) {
        self.save_browser_prefs(
            BrowserPreferences {
                show_full_url,
                ..self.browser_prefs.clone()
            },
            cx,
        );
    }

    pub(super) fn set_search_engine(
        &mut self,
        search_engine: SearchEngine,
        cx: &mut Context<Self>,
    ) {
        self.save_browser_prefs(
            BrowserPreferences {
                search_engine,
                ..self.browser_prefs.clone()
            },
            cx,
        );
    }

    pub(super) fn save_browser_prefs(&mut self, next: BrowserPreferences, cx: &mut Context<Self>) {
        let rt = self.state.read(cx).runtime.clone();
        match rt.settings().set_browser_preferences(next) {
            Ok(saved) => {
                crate::browser::sync_download_preferences(&saved);
                self.browser_prefs = saved.clone();
                self.state.update(cx, |s, cx| {
                    s.browser_prefs = saved;
                    cx.notify();
                });
                cx.notify();
            }
            Err(err) => {
                self.push_pw_toast(format!("Failed to save browser setting: {err}"), true, cx)
            }
        }
    }
}

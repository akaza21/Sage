//! Browser & Preview section for `SettingsView`: persisted browser preferences
//! and pinned web apps list with inline Edit controls.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use sage_workbench_store::{PinnedAppAccess, PinnedAppRecord, PinnedAppScope};

use super::SettingsView;
use super::browser_ops::{
    render_delete_controls, render_pinned_app_editor, render_preview_runtime_card,
};
use super::ui::{
    action_button, divider, section_header, setting_row, status_badge, subcard, switch_control,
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
    let dev_mode = view.browser_dev_mode;

    v_flex()
        .gap_4()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(section_header(
                    "Browser & Preview",
                    "Address display, pinned web app permissions, CDP access, and lazy Preview runtime.",
                    palette,
                ))
                .child(action_button(
                    "refresh-pinned-apps",
                    if view.pinned_apps_loading {
                        "Loading..."
                    } else {
                        "Refresh"
                    },
                    IconName::RefreshCw,
                    view.pinned_apps_loading,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.refresh_pinned_apps(cx);
                    }),
                )),
        )
        .child(
            subcard(palette)
                .gap_3()
                .child(setting_row(
                    "Show Full URL",
                    "Display scheme and full path instead of shortened hostname in Preview.",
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
                    "Developer Mode (CDP Access)",
                    "Allow bounded Chrome DevTools Protocol inspection methods during Preview sessions.",
                    palette,
                    h_flex()
                        .items_center()
                        .gap_2()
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
                )),
        )
        .child(
            subcard(palette)
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            v_flex()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .text_color(palette.text_primary)
                                        .child("Pinned Web Apps"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(palette.text_muted)
                                        .child(scope_note),
                                ),
                        )
                        .child(status_badge(
                            format!("{} saved", view.pinned_apps.len()),
                            palette.row_selected,
                            palette.text_secondary,
                        )),
                )
                .child(divider(palette))
                .when(
                    view.pinned_apps_loading && view.pinned_apps.is_empty(),
                    |el| {
                        el.child(
                            div()
                                .py_2()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child("Loading pinned web apps..."),
                        )
                    },
                )
                .when(
                    !view.pinned_apps_loading && view.pinned_apps.is_empty(),
                    |el| {
                        el.child(div().py_2().text_xs().text_color(palette.text_muted).child(
                            "No pinned web apps saved for this project yet. Pin a URL from \
                             the Preview pane in Agent mode.",
                        ))
                    },
                )
                .children(view.pinned_apps.iter().enumerate().map(|(idx, app)| {
                    let confirming = view.confirm_delete_pinned.as_deref() == Some(app.id.as_str());
                    let editing = view.editing_pinned_app_id.as_deref() == Some(app.id.as_str());
                    render_pinned_app_row(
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
                    )
                })),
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

    v_flex()
        .gap_2()
        .when(idx > 0, |el| {
            el.pt_2().border_t_1().border_color(palette.hairline)
        })
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_1()
                        .min_w_0()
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
                                .text_xs()
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .child(monogram),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(palette.text_primary)
                                        .truncate()
                                        .child(app.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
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
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(status_badge(
                            scope_label,
                            palette.row_selected,
                            palette.text_secondary,
                        ))
                        .child(status_badge(
                            access_label,
                            palette.composer,
                            palette.text_muted,
                        ))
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

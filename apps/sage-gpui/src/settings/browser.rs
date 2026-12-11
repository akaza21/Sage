//! Browser & Preview section for `SettingsView`: pinned web apps and lazy preview status.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use sage_workbench_store::{PinnedAppAccess, PinnedAppRecord, PinnedAppScope};

use super::SettingsView;
use super::nav::SettingsSection;
use super::ui::{action_button, divider, meta_kv, section_header, status_badge, subcard};
use crate::theme::SagePalette;

pub(super) fn render_browser(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let project_name = view
        .state
        .read(cx)
        .active_project
        .as_ref()
        .map(|p| p.name.clone());
    let scope_note = match project_name {
        Some(name) => format!("Showing global pinned apps and apps pinned to {name}."),
        None => "Showing global pinned apps (no active project selected).".to_owned(),
    };

    v_flex()
        .gap_4()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(section_header(
                    "Browser & Preview",
                    "Pinned web apps for the active project and lazy Preview runtime status.",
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
                    render_pinned_app_row(
                        app,
                        idx,
                        confirming,
                        view.pinned_apps_loading,
                        palette,
                        &mono,
                        cx,
                    )
                })),
        )
        .child(render_preview_runtime_card(palette, &mono, cx))
        .into_any_element()
}

fn render_pinned_app_row(
    app: &PinnedAppRecord,
    idx: usize,
    confirming: bool,
    loading: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let app_id = app.id.clone();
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
                        .child(render_delete_controls(
                            app_id, idx, confirming, loading, palette, cx,
                        )),
                ),
        )
        .into_any_element()
}

fn inline_pill() -> Div {
    h_flex()
        .h(px(26.0))
        .px_2()
        .rounded(px(6.0))
        .items_center()
        .justify_center()
        .text_xs()
}

fn render_delete_controls(
    app_id: String,
    idx: usize,
    confirming: bool,
    loading: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    if !confirming {
        return inline_pill()
            .id(SharedString::from(format!("delete-pinned-app-{idx}")))
            .gap(px(4.0))
            .text_color(palette.text_muted)
            .when(!loading, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(palette.danger_surface).text_color(palette.danger))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_delete_pinned = Some(app_id.clone());
                        cx.notify();
                    }))
            })
            .child(Icon::new(IconName::Delete).xsmall())
            .child("Remove")
            .into_any_element();
    }

    let confirm_btn = inline_pill()
        .id(SharedString::from(format!("confirm-delete-pinned-{idx}")))
        .bg(palette.danger_surface)
        .border_1()
        .border_color(palette.danger)
        .font_medium()
        .text_color(palette.danger)
        .when(!loading, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(palette.danger).text_color(palette.text_inverse))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.delete_pinned_app(app_id.clone(), cx);
                }))
        })
        .child("Confirm");

    let cancel_btn = inline_pill()
        .id(SharedString::from(format!("cancel-delete-pinned-{idx}")))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .text_color(palette.text_secondary)
        .cursor_pointer()
        .hover(move |s| s.bg(palette.fill_soft).text_color(palette.text_primary))
        .on_click(cx.listener(|this, _, _, cx| {
            this.confirm_delete_pinned = None;
            cx.notify();
        }))
        .child("Cancel");

    h_flex()
        .items_center()
        .gap(px(6.0))
        .child(confirm_btn)
        .child(cancel_btn)
        .into_any_element()
}

fn render_preview_runtime_card(
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    subcard(palette)
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(palette.text_primary)
                        .child("Preview Runtime"),
                )
                .child(status_badge(
                    "Lazy · on demand",
                    palette.accent_surface,
                    palette.accent_text,
                )),
        )
        .child(divider(palette))
        .child(meta_kv(
            "Lifecycle",
            "Lazy zero-idle preview — inactive surfaces unmount when closed",
            palette,
            mono,
        ))
        .child(meta_kv(
            "Preview Engine",
            "Lazy OS Headless Chromium CDP + HTTP fallback",
            palette,
            mono,
        ))
        .child(meta_kv(
            "Autofill",
            "Zero-exposure exact-origin CDP autofill (Local Vault / op / bw / rbw)",
            palette,
            mono,
        ))
        .child(
            h_flex()
                .pt_1()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(
                            "Sage keeps zero embedded browser processes running at startup or \
                             while Preview is closed.",
                        ),
                )
                .child(action_button(
                    "browser-manage-passwords",
                    "Manage Passwords ->",
                    IconName::EyeOff,
                    false,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.select_section(SettingsSection::Passwords, cx);
                    }),
                )),
        )
        .into_any_element()
}

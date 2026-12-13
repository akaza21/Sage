//! Off-UI-thread pinned app update mutations, inline pinned app editor,
//! delete confirmation controls, and preview runtime card for `settings/browser.rs`.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_workbench_store::{
    BrowserPreferences, PINNED_APPS_FILE_NAME, PinnedAppAccess, PinnedAppPatch, PinnedAppRecord,
    PinnedAppScope, PinnedAppStore,
};

use super::SettingsView;
use super::nav::SettingsSection;
use super::ui::{
    action_button, divider, meta_kv, segment_pill, segmented_bar, status_badge, subcard,
};
use crate::runtime::BackendEvent;
use crate::theme::SagePalette;

pub(super) fn render_pinned_app_editor(
    app: &PinnedAppRecord,
    idx: usize,
    active_project_id: Option<&str>,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let target_project = app
        .project_id
        .clone()
        .or_else(|| active_project_id.map(str::to_owned));
    let id_global = app.id.clone();
    let id_project = app.id.clone();
    let id_keep = app.id.clone();
    let keep_alive = app.keep_alive;

    v_flex()
        .p_2p5()
        .gap_2()
        .rounded(px(8.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child("Scope"),
                )
                .child(
                    segmented_bar(palette)
                        .child(segment_pill(
                            format!("pinned-scope-global-{idx}"),
                            "Global",
                            None,
                            app.scope == PinnedAppScope::Global,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.update_pinned_app_patch(
                                    id_global.clone(),
                                    PinnedAppPatch {
                                        scope: Some(PinnedAppScope::Global),
                                        project_id: Some(None),
                                        ..Default::default()
                                    },
                                    cx,
                                );
                            }),
                        ))
                        .when_some(target_project, |bar, pid| {
                            bar.child(segment_pill(
                                format!("pinned-scope-project-{idx}"),
                                "Project",
                                None,
                                app.scope == PinnedAppScope::Project,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.update_pinned_app_patch(
                                        id_project.clone(),
                                        PinnedAppPatch {
                                            scope: Some(PinnedAppScope::Project),
                                            project_id: Some(Some(pid.clone())),
                                            ..Default::default()
                                        },
                                        cx,
                                    );
                                }),
                            ))
                        }),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child("Agent Access"),
                )
                .child(
                    segmented_bar(palette).children(
                        [
                            (PinnedAppAccess::Off, "Agent off", "off"),
                            (PinnedAppAccess::ReadOnly, "Read-only", "ro"),
                            (PinnedAppAccess::Interactive, "Interactive", "rw"),
                        ]
                        .into_iter()
                        .map(|(access, label, tag)| {
                            let aid = app.id.clone();
                            segment_pill(
                                format!("pinned-access-{tag}-{idx}"),
                                label,
                                None,
                                app.agent_access == access,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.update_pinned_app_patch(
                                        aid.clone(),
                                        PinnedAppPatch {
                                            agent_access: Some(access),
                                            ..Default::default()
                                        },
                                        cx,
                                    );
                                }),
                            )
                        }),
                    ),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child("Keep Alive (max 2 pinned apps)"),
                )
                .child(action_button(
                    format!("pinned-keep-alive-{idx}"),
                    if keep_alive { "Enabled" } else { "Off" },
                    IconName::Check,
                    false,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.update_pinned_app_patch(
                            id_keep.clone(),
                            PinnedAppPatch {
                                keep_alive: Some(!keep_alive),
                                ..Default::default()
                            },
                            cx,
                        );
                    }),
                )),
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

pub(super) fn render_delete_controls(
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

pub(super) fn render_preview_runtime_card(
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

impl SettingsView {
    pub(super) fn update_pinned_app_patch(
        &mut self,
        app_id: String,
        patch: PinnedAppPatch,
        cx: &mut Context<Self>,
    ) {
        let (runtime, project_id) = {
            let s = self.state.read(cx);
            (
                s.runtime.clone(),
                s.active_project.as_ref().map(|p| p.id.clone()),
            )
        };
        self.pinned_apps_loading = true;
        cx.notify();

        self.pinned_apps_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let path = runtime.profile_dir().join(PINNED_APPS_FILE_NAME);
                    let store = PinnedAppStore::open(&path);
                    store.update(&app_id, patch).map_err(|e| e.to_string())?;
                    runtime.emit(BackendEvent::PinnedAppsChanged);
                    store
                        .list_for_project(project_id.as_deref())
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pinned_apps_loaded = true;
                this.pinned_apps_loading = false;
                this.pinned_apps_task = None;
                match result {
                    Ok(apps) => {
                        this.pinned_apps = apps;
                        this.push_pw_toast("Updated pinned web app.", false, cx);
                    }
                    Err(err) => {
                        this.push_pw_toast(format!("Failed to update pinned app: {err}"), true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn set_show_full_url(&mut self, show_full_url: bool, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        match runtime
            .settings()
            .set_browser_preferences(BrowserPreferences { show_full_url })
        {
            Ok(saved) => {
                self.browser_prefs = saved;
                cx.notify();
            }
            Err(err) => {
                self.push_pw_toast(format!("Failed to save browser setting: {err}"), true, cx);
            }
        }
    }

    pub(super) fn set_browser_developer_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.settings().set_browser_developer_mode(enabled) {
            Ok(saved) => {
                self.browser_dev_mode = saved;
                cx.notify();
            }
            Err(err) => {
                self.push_pw_toast(
                    format!("Failed to save developer mode setting: {err}"),
                    true,
                    cx,
                );
            }
        }
    }
}

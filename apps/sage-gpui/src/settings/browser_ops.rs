//! Off-UI-thread pinned app update mutations, inline pinned app editor,
//! delete confirmation controls, and preview runtime card for `settings/browser.rs`.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_workbench_store::{
    PINNED_APPS_FILE_NAME, PinnedAppAccess, PinnedAppPatch, PinnedAppRecord, PinnedAppScope,
    PinnedAppStore,
};

use super::SettingsView;
use super::ui::{SegmentSize, card_row, inline_pill, segment_pill, segmented_bar, switch_control};
use crate::runtime::BackendEvent;
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, toast};

pub(super) fn two_line_skeleton_row(
    id_prefix: &'static str,
    w1: f32,
    w2: f32,
    palette: &SagePalette,
    visible: bool,
) -> AnyElement {
    card_row()
        .child(
            v_flex()
                .gap(px(8.0))
                .child(crate::loading::render_skeleton(
                    SharedString::from(format!("{id_prefix}-1")),
                    px(w1),
                    px(14.0),
                    px(4.0),
                    palette,
                    visible,
                ))
                .child(crate::loading::render_skeleton(
                    SharedString::from(format!("{id_prefix}-2")),
                    px(w2),
                    px(12.0),
                    px(4.0),
                    palette,
                    visible,
                )),
        )
        .into_any_element()
}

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
    let well_bg = if palette.is_dark {
        palette.card
    } else {
        palette.window
    };

    let editor_row = |label: &'static str, control: AnyElement| {
        h_flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap_2()
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(label),
            )
            .child(control)
    };

    v_flex()
        .p(px(12.0))
        .gap(px(10.0))
        .rounded(px(8.0))
        .bg(well_bg)
        .border_1()
        .border_color(palette.hairline)
        .child(editor_row(
            "Scope",
            segmented_bar(palette)
                .child(segment_pill(
                    format!("pinned-scope-global-{idx}"),
                    "Global",
                    None,
                    app.scope == PinnedAppScope::Global,
                    SegmentSize::Regular,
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
                        SegmentSize::Regular,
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
                })
                .into_any_element(),
        ))
        .child(editor_row(
            "Agent Access",
            segmented_bar(palette)
                .children(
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
                            SegmentSize::Regular,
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
                )
                .into_any_element(),
        ))
        .child(editor_row(
            "Keep Alive (max 2 pinned apps)",
            switch_control(
                format!("pinned-keep-alive-{idx}"),
                "Keep alive",
                keep_alive,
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
            )
            .into_any_element(),
        ))
        .into_any_element()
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
                    .button_stop("Remove", &palette)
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
                .hover(move |s| s.bg(palette.danger).text_color(gpui::white()))
                .button_stop("Confirm", &palette)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.delete_pinned_app(app_id.clone(), cx);
                }))
        })
        .child("Confirm");

    let cancel_btn = inline_pill()
        .id(SharedString::from(format!("delete-pinned-app-{idx}")))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .text_color(palette.text_secondary)
        .cursor_pointer()
        .hover(move |s| s.bg(palette.fill_soft).text_color(palette.text_primary))
        .button_stop("Cancel", &palette)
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
                    let store = PinnedAppStore::open(&path).map_err(|e| e.to_string())?;
                    store.update(&app_id, patch).map_err(|e| e.to_string())?;
                    runtime.emit(BackendEvent::PinnedAppsChanged);
                    store
                        .list_for_project(project_id.as_deref())
                        .map(|(_, apps)| apps)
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
                        toast(&this.state, "Updated pinned web app.", false, cx);
                    }
                    Err(err) => {
                        let msg = format!("Failed to update pinned app: {err}");
                        toast(&this.state, msg, true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }
}

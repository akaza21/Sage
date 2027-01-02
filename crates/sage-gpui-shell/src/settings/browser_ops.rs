//! Off-UI-thread pinned app update mutations, compact pinned app row (with Agent access badge),
//! and inline pinned app editor for `settings/browser.rs`.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, prelude::FluentBuilder as _, px,
};
use gpui_component::{StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::{
    PINNED_APPS_FILE_NAME, PinnedAppAccess, PinnedAppError, PinnedAppPatch, PinnedAppRecord,
    PinnedAppScope, PinnedAppStore,
};

use super::SettingsView;
use super::rows::{choice_pills, count_badge, delete_button, muted_text, row_title};
use super::ui::{action_button, card_row, segmented_bar, status_badge, switch_control};
use sage_gpui_core::loading::render_skeleton;
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, toast, words};

pub(super) fn two_line_skeleton_row(
    id_prefix: &'static str,
    w1: f32,
    w2: f32,
    palette: &SagePalette,
    visible: bool,
) -> Div {
    let lines = [(1, w1, 14.0), (2, w2, 12.0)].map(|(line, width, height)| {
        let id = format!("{id_prefix}-{line}");
        render_skeleton(id, px(width), px(height), px(4.0), palette, visible)
    });
    card_row().child(v_flex().gap(px(8.0)).children(lines))
}

fn display_domain(url: &str) -> String {
    let trimmed = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    trimmed
        .split('/')
        .next()
        .filter(|host| !host.is_empty())
        .unwrap_or(url)
        .to_owned()
}

fn next_agent_access(current: PinnedAppAccess) -> PinnedAppAccess {
    match current {
        PinnedAppAccess::Off => PinnedAppAccess::ReadOnly,
        PinnedAppAccess::ReadOnly => PinnedAppAccess::Interactive,
        PinnedAppAccess::Interactive => PinnedAppAccess::Off,
    }
}

pub(super) fn render_pinned_app_row(
    view: &SettingsView,
    app: &PinnedAppRecord,
    idx: usize,
    active_project_id: Option<&str>,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let loading = view.pinned_apps_loading;
    let editing = view.editing_pinned_app_id.as_ref() == Some(&app.id);
    let (edit_id, delete_id, access_id) = (app.id.clone(), app.id.clone(), app.id.clone());
    let monogram = app
        .icon_value
        .clone()
        .filter(|val| !val.is_empty() && !val.starts_with("data:"))
        .unwrap_or_else(|| {
            app.title
                .chars()
                .next()
                .unwrap_or('A')
                .to_uppercase()
                .to_string()
        });
    let scope_label = match app.scope {
        PinnedAppScope::Global => "All workspaces",
        PinnedAppScope::Project => "Workspace",
    };
    let (access_label, access_bg, access_fg) = match app.agent_access {
        PinnedAppAccess::Off => ("Agent: Off", palette.well(), palette.text_muted),
        PinnedAppAccess::ReadOnly => (
            "Agent: Read-only",
            palette.accent_surface,
            palette.accent_text,
        ),
        PinnedAppAccess::Interactive => (
            "Agent: Interactive",
            palette.accent_surface,
            palette.accent_text,
        ),
    };
    let next_access = next_agent_access(app.agent_access);
    let access_badge = h_flex()
        .id(SharedString::from(format!("pinned-agent-access-{idx}")))
        .debug_selector(move || format!("pinned-agent-access-{idx}"))
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .bg(access_bg)
        .border_1()
        .border_color(palette.hairline)
        .text_size(ui_px(11.5))
        .font_medium()
        .text_color(access_fg)
        .cursor_pointer()
        .hover(move |s| s.border_color(palette.hairline_strong))
        .button_stop(format!("{} {access_label}", app.title), &palette)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.update_pinned_app_patch(
                access_id.clone(),
                PinnedAppPatch {
                    agent_access: Some(next_access),
                    ..Default::default()
                },
                cx,
            );
        }))
        .child(access_label);

    let icon = words(11.5, palette.text_primary, monogram)
        .size(px(26.0))
        .rounded(px(7.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .font_semibold();
    let domain = muted_text(px(11.5), display_domain(&app.url), palette).font_family(mono.clone());
    let edit = action_button(
        format!("edit-pinned-app-{idx}"),
        if editing { "Done" } else { "Edit" },
        AssetIcon::Pencil,
        loading,
        palette,
        cx.listener(move |this, _, _, cx| {
            this.editing_pinned_app_id = (!editing).then(|| edit_id.clone());
            cx.notify();
        }),
    );
    let remove = delete_button(
        view,
        format!("delete-pinned-app-{}", app.id),
        ("Remove", "Confirm".to_owned()),
        loading,
        palette,
        cx,
        move |this, cx| this.delete_pinned_app(delete_id.clone(), cx),
    );
    let keep_alive = app
        .keep_alive
        .then(|| status_badge("Keep alive", palette.accent_surface, palette.accent_text));

    card_row()
        .gap(px(10.0))
        .child(
            h_flex()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    h_flex()
                        .gap(px(10.0))
                        .flex_1()
                        .min_w(px(190.0))
                        .child(icon)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.0))
                                .child(row_title(app.title.clone(), palette).truncate())
                                .child(domain.truncate()),
                        ),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(count_badge(scope_label, palette))
                        .child(access_badge)
                        .children(keep_alive)
                        .child(edit)
                        .child(remove),
                ),
        )
        .when(editing, |row| {
            row.child(render_pinned_app_editor(
                app,
                idx,
                active_project_id,
                palette,
                cx,
            ))
        })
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
    let (id_scope, id_access, id_keep) = (app.id.clone(), app.id.clone(), app.id.clone());
    let keep_alive = app.keep_alive;
    let global = (
        format!("pinned-scope-global-{idx}"),
        "All workspaces",
        PinnedAppScope::Global,
    );
    let project = (
        format!("pinned-scope-project-{idx}"),
        "Workspace",
        PinnedAppScope::Project,
    );
    let scopes = [global]
        .into_iter()
        .chain(target_project.is_some().then_some(project));
    let editor_row = |label: &'static str, control: AnyElement| {
        h_flex()
            .justify_between()
            .flex_wrap()
            .gap_2()
            .child(muted_text(px(12.0), label, palette))
            .child(control)
    };

    v_flex()
        .p(px(12.0))
        .gap(px(10.0))
        .rounded(px(8.0))
        .bg(palette.well())
        .border_1()
        .border_color(palette.hairline)
        .child(editor_row(
            "Scope",
            segmented_bar(palette)
                .children(choice_pills(
                    scopes,
                    &app.scope,
                    palette,
                    cx,
                    move |this, scope, _, cx| {
                        let project = (scope == PinnedAppScope::Project)
                            .then(|| target_project.clone())
                            .flatten();
                        let patch = PinnedAppPatch {
                            scope: Some(scope),
                            project_id: Some(project),
                            ..Default::default()
                        };
                        this.update_pinned_app_patch(id_scope.clone(), patch, cx);
                    },
                ))
                .into_any_element(),
        ))
        .child(editor_row(
            "Agent Access",
            segmented_bar(palette)
                .children(choice_pills(
                    [
                        ("off", "Agent off", PinnedAppAccess::Off),
                        ("ro", "Read-only", PinnedAppAccess::ReadOnly),
                        ("rw", "Interactive", PinnedAppAccess::Interactive),
                    ]
                    .map(|(tag, label, access)| {
                        (format!("pinned-access-{tag}-{idx}"), label, access)
                    }),
                    &app.agent_access,
                    palette,
                    cx,
                    move |this, access, _, cx| {
                        let patch = PinnedAppPatch {
                            agent_access: Some(access),
                            ..Default::default()
                        };
                        this.update_pinned_app_patch(id_access.clone(), patch, cx);
                    },
                ))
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

impl SettingsView {
    pub(super) fn update_pinned_app_patch(
        &mut self,
        app_id: String,
        patch: PinnedAppPatch,
        cx: &mut Context<Self>,
    ) {
        self.change_pinned_apps(
            move |runtime, project_id| {
                let path = runtime.profile_dir().join(PINNED_APPS_FILE_NAME);
                let store = PinnedAppStore::open(&path)?;
                store.update(&app_id, patch)?;
                runtime.emit(BackendEvent::PinnedAppsChanged);
                let (_, apps) = store.list_for_project(project_id)?;
                Ok::<_, PinnedAppError>(apps)
            },
            ("Updated pinned web app.", "Could not update pinned app"),
            cx,
        );
    }

    pub(super) fn delete_pinned_app(&mut self, app_id: String, cx: &mut Context<Self>) {
        self.change_pinned_apps(
            move |runtime, project_id| runtime.delete_pinned_app(&app_id, project_id),
            ("Removed pinned web app.", "Could not delete pinned app"),
            cx,
        );
    }

    fn change_pinned_apps<E: std::fmt::Display + Send + 'static>(
        &mut self,
        change: impl FnOnce(&BackendRuntime, Option<&str>) -> Result<Vec<PinnedAppRecord>, E>
        + Send
        + 'static,
        (done, failed): (&'static str, &'static str),
        cx: &mut Context<Self>,
    ) {
        let project_id = self.active_project_id(cx);
        self.pinned_apps_loading = true;
        self.pinned_apps_task = self.in_background(
            cx,
            move |runtime| change(&runtime, project_id.as_deref()),
            move |this, apps, cx| {
                this.pinned_apps_loaded = true;
                this.pinned_apps_loading = false;
                match apps {
                    Ok(apps) => {
                        this.pinned_apps = apps;
                        toast(&this.state, done, false, cx);
                    }
                    Err(err) => toast(&this.state, format!("{failed}: {err}"), true, cx),
                }
            },
        );
    }
}

//! Off-UI-thread pinned app update mutations, inline pinned app editor,
//! and preview runtime card for `settings/browser.rs`.

use gpui::{AnyElement, Context, Div, IntoElement, ParentElement, Styled, px};
use gpui_component::{h_flex, v_flex};
use sage_workbench_store::{
    PINNED_APPS_FILE_NAME, PinnedAppAccess, PinnedAppError, PinnedAppPatch, PinnedAppRecord,
    PinnedAppScope, PinnedAppStore,
};

use super::SettingsView;
use super::rows::{choice_pills, muted_text};
use super::ui::{card_row, segmented_bar, switch_control};
use sage_gpui_core::loading::render_skeleton;
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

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
        "Global",
        PinnedAppScope::Global,
    );
    let project = (
        format!("pinned-scope-project-{idx}"),
        "Project",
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

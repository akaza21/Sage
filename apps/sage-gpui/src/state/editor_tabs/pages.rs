//! Tabs that are not files: Settings and Welcome, and what Editor shows at the start.

use std::cmp::Reverse;
use std::collections::HashSet;

use gpui::{AppContext as _, Context};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::project::ProjectListItem;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_workbench_store::{EditorPlace, EditorValue};

use super::{EditorTab, EditorTabKind, WorkbenchState};
use crate::state::EditorRailTab;

pub(crate) const STARTUP_EDITOR: &str = "workbench.startupEditor";

impl EditorTab {
    pub fn settings() -> Self {
        Self {
            id: "settings".into(),
            title: "Settings".into(),
            kind: EditorTabKind::Settings,
            place: EditorPlace::default(),
        }
    }

    pub fn welcome() -> Self {
        Self {
            id: "welcome".into(),
            title: "Welcome".into(),
            kind: EditorTabKind::Welcome,
            place: EditorPlace::default(),
        }
    }
}

impl WorkbenchState {
    pub(super) fn open_tab_once(&mut self, tab: EditorTab, cx: &mut Context<Self>) {
        self.use_side_of_tab(&tab.id);
        if !self.editor_tabs.iter().any(|open| open.id == tab.id) {
            if !self.ensure_editor_tab_slot() {
                cx.notify();
                return;
            }
            self.editor_tabs.push(tab.clone());
        }
        self.active_editor_tab_id = Some(tab.id);
        self.ask_editor_focus();
        self.show_editor_code();
        self.save_editor_tabs_soon(cx);
        cx.notify();
    }

    pub fn open_welcome(&mut self, cx: &mut Context<Self>) {
        self.open_tab_once(EditorTab::welcome(), cx);
    }

    pub fn shows_welcome_at_start(&self) -> bool {
        self.editor_settings.get(STARTUP_EDITOR) == Some(&EditorValue::Text("welcomePage"))
    }

    pub fn toggle_welcome_at_start(&mut self, cx: &mut Context<Self>) {
        let page = if self.shows_welcome_at_start() {
            "none"
        } else {
            "welcomePage"
        };
        self.save_editor_setting(STARTUP_EDITOR, page.into(), cx);
    }

    pub fn show_startup_editor(&mut self) {
        if self.shows_welcome_at_start() && self.editor_tabs.is_empty() {
            let tab = EditorTab::welcome();
            self.active_editor_tab_id = Some(tab.id.clone());
            self.editor_tabs.push(tab);
        }
    }

    pub(crate) fn listed_projects(&self) -> impl Iterator<Item = &ProjectListItem> {
        self.listed_projects_on(self.active_host_id())
    }

    pub(crate) fn listed_projects_on(
        &self,
        host_id: HostId,
    ) -> impl Iterator<Item = &ProjectListItem> {
        self.projects_on(host_id)
            .iter()
            .filter(|project| !project.worktree_deleted)
    }

    pub(crate) fn recent_folders(&self) -> Vec<&ProjectListItem> {
        let open_id = self.active_project.as_ref().map(|project| &project.id);
        let mut others: Vec<_> = self
            .listed_projects()
            .filter(|project| Some(&project.id) != open_id)
            .filter(|project| !self.async_refresh.missing_folders.contains(&project.id))
            .collect();
        others.sort_by_key(|project| Reverse(project.last_opened_at));
        let mut listed: HashSet<_> = self
            .projects
            .iter()
            .filter(|project| Some(&project.id) == open_id)
            .map(|project| (&project.parent_path, &project.name))
            .collect();
        others.retain(|project| listed.insert((&project.parent_path, &project.name)));
        others.truncate(10);
        others
    }

    pub(crate) fn find_missing_folders(&self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let listed: Vec<_> = self
            .projects
            .iter()
            .map(|project| project.id.clone())
            .collect();
        cx.spawn(async move |this, cx| {
            let missing = cx
                .background_spawn(async move {
                    let is_missing = |id: &String| runtime.missing_project_folder(id).is_some();
                    listed.into_iter().filter(is_missing).collect()
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.async_refresh.missing_folders != missing {
                    state.async_refresh.missing_folders = missing;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_recent_folder(&self, project: &ProjectListItem, cx: &mut Context<Self>) {
        let (id, name, runtime) = (
            project.id.clone(),
            project.name.clone(),
            self.runtime.clone(),
        );
        cx.spawn(async move |this, cx| {
            let project_id = id.clone();
            let gone = cx
                .background_spawn(async move { runtime.missing_project_folder(&project_id) })
                .await;
            let _ = this.update(cx, |state, cx| match gone {
                Some(folder) => {
                    let words = format!("The folder of “{name}” is gone: {}", folder.display());
                    state.push_toast(words, true);
                    state.async_refresh.missing_folders.insert(id);
                    cx.notify();
                }
                None => state.open_project_folder(&id, cx),
            });
        })
        .detach();
    }

    pub fn open_diff_in_editor_from_chat(
        &mut self,
        project_id: String,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) {
        let origin = self.prepare_editor_origin_from_chat(cx);
        if self.open_diff_tab_for_project(project_id, resource, cx)
            && let Some(origin) = origin
        {
            self.editor_origin = Some(origin);
            cx.notify();
        }
    }

    pub fn selected_pr_url(&self) -> Option<&str> {
        self.editor_folders.selected_pr_url.as_deref()
    }

    pub fn open_pull_request_in_editor_from_chat(
        &mut self,
        pr_url: String,
        cx: &mut Context<Self>,
    ) {
        self.editor_folders.selected_pr_url = Some(pr_url);
        self.open_source_control_in_editor_from_chat(EditorRailTab::PullRequest, cx);
    }

    pub fn open_source_control_in_editor_from_chat(
        &mut self,
        rail_tab: EditorRailTab,
        cx: &mut Context<Self>,
    ) {
        let origin = self.prepare_editor_origin_from_chat(cx);
        self.editor_rail_tab = rail_tab;
        self.sidebar_collapsed = false;
        self.switch_window_mode_preserving_origin(WorkbenchWindowMode::Editor, cx);
        if let Some(origin) = origin {
            self.editor_origin = Some(origin);
        }
        self.sync_branch_pull_requests();
        cx.notify();
    }

    pub fn open_files_in_editor_from_chat(&mut self, cx: &mut Context<Self>) {
        self.pending_editor_explorer = Some(None);
        self.open_source_control_in_editor_from_chat(EditorRailTab::Explorer, cx);
    }

    pub fn open_folder_in_editor_from_chat(
        &mut self,
        root_id: String,
        rel_path: String,
        cx: &mut Context<Self>,
    ) {
        self.pending_editor_explorer = Some(Some((root_id, rel_path)));
        self.open_source_control_in_editor_from_chat(EditorRailTab::Explorer, cx);
    }
}

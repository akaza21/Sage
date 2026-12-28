use std::path::Path;
use std::sync::Arc;

use gpui::Context;
use sage_domain::project::ProjectSummary;
use sage_host_protocol::id::HostId;
use sage_repo_state::RefreshReason;
use sage_workbench_store::ProjectRegistryStore as _;

use crate::state::{WorkbenchState, WorkbenchWindowMode};

impl WorkbenchState {
    pub fn open_project_folder(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.switch_project_async(project_id, None, None, true, cx);
    }

    pub fn open_project_in_agent_async(&mut self, project_id: &str, cx: &mut Context<Self>) {
        self.switch_project_async(
            project_id,
            None,
            Some(WorkbenchWindowMode::Agent),
            false,
            cx,
        );
    }

    pub(crate) fn switch_project_async(
        &mut self,
        project_id: &str,
        preferred_chat_id: Option<String>,
        window_mode: Option<WorkbenchWindowMode>,
        record_nav: bool,
        cx: &mut Context<Self>,
    ) {
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        let generation = self.project_switch_gen;
        let already_active = self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == project_id);
        if already_active && !self.runtime.has_project_switch_in_flight() {
            if let Some(mode) = window_mode {
                self.set_window_mode(mode, cx);
            }
            if record_nav {
                self.record_current_nav_entry();
            }
            cx.notify();
            return;
        }
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            self.active_project = Some(self.remote_placeholder_project(project_id));
            self.clear_remote_repos(project_id);
            if window_mode == Some(WorkbenchWindowMode::Agent) {
                self.active_chat_id = None;
            } else if let Some(pref) = preferred_chat_id.clone() {
                self.active_chat_id = Some(pref);
            }
            if let Some(mode) = window_mode {
                self.set_window_mode(mode, cx);
            }
            if record_nav {
                self.record_current_nav_entry();
            }
            self.queue_visible_chat_loads();
            self.flush_pending_chat_loads(cx);
            self.spawn_remote_switch_project(host_id, project_id.to_owned(), preferred_chat_id, cx);
            cx.notify();
            return;
        }
        self.async_refresh.local_project_switch_gen =
            self.async_refresh.local_project_switch_gen.wrapping_add(1);
        let local_gen = self.async_refresh.local_project_switch_gen;
        let pid = project_id.to_owned();
        let rt = self.runtime.clone();
        let ticket = Arc::new(rt.begin_project_switch());
        let ticket_bg = Arc::clone(&ticket);
        cx.spawn(async move |this, cx| {
            let _keep_in_flight = ticket;
            let pid_bg = pid.clone();
            let rt_bg = rt.clone();
            let res = cx
                .background_executor()
                .spawn(async move { rt_bg.switch_project_if_current(&pid_bg, &ticket_bg) })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.active_host_id() != HostId::Local {
                    if state.async_refresh.local_project_switch_gen == local_gen
                        && let Ok(Some(snap)) = res
                    {
                        state.store_background_bootstrap_snapshot(HostId::Local, snap);
                        state.ensure_thread_list(cx);
                        cx.notify();
                    }
                    return;
                }
                if state.project_switch_gen != generation {
                    if state.async_refresh.local_project_switch_gen == local_gen
                        && let Ok(Some(snap)) = res
                    {
                        state.apply_bootstrap_snapshot_with_cx(snap, None, cx);
                        state.flush_pending_chat_loads(cx);
                        cx.notify();
                    }
                    return;
                }
                match res {
                    Ok(Some(snap)) => {
                        if window_mode == Some(WorkbenchWindowMode::Agent) {
                            state.active_chat_id = None;
                        }
                        state.apply_bootstrap_snapshot_with_cx(snap, preferred_chat_id, cx);
                        state.flush_pending_chat_loads(cx);
                        if !state.is_active_project_private() {
                            state.refresh_repo_state(&pid, RefreshReason::ProjectActivated);
                        }
                        if let Some(mode) = window_mode {
                            state.set_window_mode(mode, cx);
                        }
                        if record_nav {
                            state.record_current_nav_entry();
                        }
                    }
                    Ok(None) => return,
                    Err(err) => {
                        state.push_toast(format!("Could not open the project: {err}"), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::state) fn switch_project_async_or_bootstrap(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) {
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            self.spawn_remote_switch_project(host_id, project_id.to_owned(), None, cx);
            return;
        }
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        self.async_refresh.local_project_switch_gen =
            self.async_refresh.local_project_switch_gen.wrapping_add(1);
        let generation = self.project_switch_gen;
        let local_gen = self.async_refresh.local_project_switch_gen;
        let pid = project_id.to_owned();
        let rt = self.runtime.clone();
        let ticket = Arc::new(rt.begin_project_switch());
        let ticket_bg = Arc::clone(&ticket);
        cx.spawn(async move |this, cx| {
            let _keep_in_flight = ticket;
            let rt_bg = rt.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    match rt_bg.switch_project_if_current(&pid, &ticket_bg) {
                        Ok(Some(snap)) => Ok(Some(snap)),
                        Ok(None) => Ok(None),
                        Err(_) => rt_bg.bootstrap().map(Some),
                    }
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.active_host_id() != HostId::Local {
                    if state.async_refresh.local_project_switch_gen == local_gen
                        && let Ok(Some(snap)) = res
                    {
                        state.store_background_bootstrap_snapshot(HostId::Local, snap);
                        state.ensure_thread_list(cx);
                        cx.notify();
                    }
                    return;
                }
                if state.project_switch_gen != generation
                    && state.async_refresh.local_project_switch_gen != local_gen
                {
                    return;
                }
                match res {
                    Ok(Some(snap)) => state.apply_bootstrap_snapshot_with_cx(snap, None, cx),
                    Ok(None) => return,
                    Err(err) => state.apply_bootstrap_error(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::state) fn ensure_project_active(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ensure_project_active_selecting(project_id, None, cx)
    }

    pub(in crate::state) fn ensure_project_active_selecting(
        &mut self,
        project_id: &str,
        preferred_chat_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == project_id)
            && !self.runtime.has_project_switch_in_flight()
        {
            return true;
        }
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            self.active_project = Some(self.remote_placeholder_project(project_id));
            self.clear_remote_repos(project_id);
            if let Some(pref) = preferred_chat_id.clone() {
                self.active_chat_id = Some(pref);
            }
            self.queue_visible_chat_loads();
            self.flush_pending_chat_loads(cx);
            self.spawn_remote_switch_project(host_id, project_id.to_owned(), preferred_chat_id, cx);
            return true;
        }
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        self.async_refresh.local_project_switch_gen =
            self.async_refresh.local_project_switch_gen.wrapping_add(1);
        match self.runtime.switch_project_if_not_superseded(project_id) {
            Ok(Some(snap)) => {
                self.apply_bootstrap_snapshot_with_cx(snap, preferred_chat_id, cx);
                self.flush_pending_chat_loads(cx);
                if !self.is_active_project_private() {
                    self.refresh_repo_state(project_id, RefreshReason::ProjectActivated);
                }
                true
            }
            Ok(None) => false,
            Err(err) => {
                self.push_toast(format!("Could not open the project: {err}"), true);
                cx.notify();
                false
            }
        }
    }

    /// Switches to `project_id` first if needed while recording cross-project navigation history.
    pub fn select_chat_in_project(
        &mut self,
        project_id: &str,
        chat_id: String,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ensure_nav_history_seeded();
        let switched = self
            .active_project
            .as_ref()
            .is_none_or(|p| p.id != project_id);
        if !self.ensure_project_active_selecting(project_id, Some(chat_id.clone()), cx) {
            return false;
        }
        if switched {
            self.record_current_nav_entry();
            self.mark_chat_read(project_id, &chat_id);
            self.drain_queued_prompt_if_idle(&chat_id, cx);
            self.request_composer_focus();
            cx.notify();
        } else {
            self.select_chat(chat_id, cx);
        }
        true
    }

    pub(in crate::state) fn reload_bootstrap_async(
        &mut self,
        preferred_chat_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.async_refresh.threads.host_changed(HostId::Local);
        if self.active_host_id().is_remote() {
            return;
        }
        let switch_gen = self.project_switch_gen;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { rt.bootstrap() })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.active_host_id() != HostId::Local {
                    if let Ok(snap) = res
                        && !state.runtime.has_project_switch_in_flight()
                    {
                        state.store_background_bootstrap_snapshot(HostId::Local, snap);
                        state.ensure_thread_list(cx);
                        cx.notify();
                    }
                    return;
                }
                if state.project_switch_gen != switch_gen
                    || state.runtime.has_project_switch_in_flight()
                {
                    return;
                }
                match res {
                    Ok(snap) => state.apply_bootstrap_snapshot_with_cx(snap, preferred_chat_id, cx),
                    Err(err) => state.apply_bootstrap_error(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::state) fn apply_bootstrap_error(&mut self, err: sage_core::error::AppError) {
        self.bootstrap_error = Some(err.to_string());
        self.bootstrap_loaded = true;
        if self.active_host_id().is_local()
            && let Ok(projects) = self.runtime.database().project_list()
        {
            self.projects = projects;
            self.rail_revision = self.rail_revision.wrapping_add(1);
        }
    }

    pub(super) fn open_folder_context(&self) -> (bool, Option<String>, Option<String>) {
        let from_surface = self.window_mode == WorkbenchWindowMode::Surface;
        let attach_private = (!from_surface && self.is_active_project_private())
            .then(|| self.active_chat_id.clone())
            .flatten()
            .filter(|cid| {
                self.chat_pages
                    .get(cid)
                    .is_none_or(|l| l.page.sessions.as_slice().is_empty())
            });
        (
            from_surface,
            attach_private,
            self.active_project.as_ref().map(|p| p.id.clone()),
        )
    }

    pub(super) fn finish_open_new_folder(
        &mut self,
        folder: &Path,
        from_surface: bool,
        attach_private: Option<String>,
        shown: Option<&str>,
        result: sage_core::error::AppResult<(
            sage_domain::project::BootstrapSnapshot,
            Option<String>,
        )>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let (snap, new_pid) = match result {
            Ok(res) => res,
            Err(err) => {
                self.push_toast(
                    format!("Could not open the folder: {}", err.public_message()),
                    true,
                );
                return None;
            }
        };
        if let (Some(cid), Some(_)) = (attach_private, new_pid.as_deref()) {
            self.apply_bootstrap_snapshot_with_cx(snap, Some(cid), cx);
        } else if new_pid.as_deref() != shown {
            self.active_chat_id = None;
            self.apply_bootstrap_snapshot_with_cx(snap, None, cx);
        }
        if from_surface {
            self.choose_new_thread_project(new_pid.as_deref(), cx);
        } else if let Some(pid) = &new_pid {
            self.refresh_repo_state(pid, RefreshReason::ProjectActivated);
        }
        self.push_toast(format!("Opened {}", folder.display()), false);
        new_pid
    }

    fn clear_remote_repos(&mut self, project_id: &str) {
        self.async_refresh.repo_project = Some(project_id.to_owned());
        self.async_refresh.repo_generation = 0;
        self.repositories = crate::state::repo_state_ops::empty_repo_status();
        self.git_revision = self.git_revision.wrapping_add(1);
        self.sync_branch_pull_requests();
    }

    fn remote_placeholder_project(&self, project_id: &str) -> ProjectSummary {
        let mut threads = self.hosts.cached_threads.values().flatten();
        let name = (self.all_chat_containers().find(|p| p.id == project_id))
            .map(|p| p.name.clone())
            .or_else(|| {
                let row = threads.find(|r| r.thread.project_id == project_id)?;
                Some(
                    row.thread
                        .project_name
                        .clone()
                        .unwrap_or_else(|| "No project".into()),
                )
            })
            .unwrap_or_else(|| "Project".into());
        ProjectSummary {
            is_internal: false,
            id: project_id.to_owned(),
            name,
            roots: Vec::new(),
        }
    }
}

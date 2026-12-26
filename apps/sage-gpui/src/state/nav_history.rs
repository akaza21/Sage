//! Workbench Back/Forward navigation history across projects, chats, Surface pages, and levels.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemotePath};
use sage_repo_state::RefreshReason;
use sage_workbench_store::SurfacePreferences;

use super::{NavHistoryEntry, SurfacePage, WorkbenchState};

const MAX_NAV_HISTORY: usize = 64;

impl WorkbenchState {
    pub(super) fn current_nav_entry(&self) -> Option<NavHistoryEntry> {
        let host_id = self.active_host_id();
        match self.window_mode {
            WorkbenchWindowMode::Surface => Some(NavHistoryEntry::Surface {
                page: self.surface_page,
            }),
            WorkbenchWindowMode::Editor => Some(NavHistoryEntry::Editor {
                host_id,
                project_id: self.active_project.as_ref().map(|p| p.id.clone()),
                tab_id: self.active_editor_tab_id.clone(),
            }),
            WorkbenchWindowMode::Agent => match (&self.active_project, &self.active_chat_id) {
                (Some(proj), Some(cid)) => Some(NavHistoryEntry::AgentChat {
                    host_id,
                    project_id: proj.id.clone(),
                    chat_id: cid.clone(),
                }),
                _ => Some(NavHistoryEntry::Agent { host_id }),
            },
        }
    }

    pub(super) fn seed_nav_history(&mut self) {
        if self.nav_history.is_empty() {
            self.record_current_nav_entry();
        }
    }

    pub(super) fn ensure_nav_history_seeded(&mut self) {
        self.seed_nav_history();
        if self.window_mode == WorkbenchWindowMode::Editor {
            self.record_current_nav_entry();
        }
    }

    pub(super) fn push_nav_history(&mut self, entry: NavHistoryEntry) {
        if self.nav_replaying || self.nav_history.get(self.nav_cursor) == Some(&entry) {
            return;
        }
        if self.nav_cursor + 1 < self.nav_history.len() {
            self.nav_history.truncate(self.nav_cursor + 1);
        }
        self.nav_history.push(entry);
        if self.nav_history.len() > MAX_NAV_HISTORY {
            self.nav_history.remove(0);
        }
        self.nav_cursor = self.nav_history.len().saturating_sub(1);
    }

    pub(super) fn record_current_nav_entry(&mut self) {
        if let Some(entry) = self.current_nav_entry() {
            self.push_nav_history(entry);
        }
    }

    pub(super) fn record_one_nav_step<R>(&mut self, step: impl FnOnce(&mut Self) -> R) -> R {
        self.ensure_nav_history_seeded();
        let replaying = std::mem::replace(&mut self.nav_replaying, true);
        let result = step(self);
        self.nav_replaying = replaying;
        self.record_current_nav_entry();
        result
    }

    pub fn open_surface_page(&mut self, page: SurfacePage, cx: &mut Context<Self>) {
        self.record_one_nav_step(|s| {
            s.surface_page = page;
            s.hovered_rail_pinned_app = None;
            s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        });
        cx.notify();
    }

    pub fn open_chat_in_agent(
        &mut self,
        project_id: &str,
        chat_id: String,
        cx: &mut Context<Self>,
    ) -> bool {
        self.record_one_nav_step(|s| {
            let target_host = s.host_id_for_chat(&chat_id);
            if target_host != s.active_host_id() {
                s.switch_host(target_host, cx);
            }
            let opened = s.select_chat_in_project(project_id, chat_id, cx);
            if opened {
                s.set_window_mode(WorkbenchWindowMode::Agent, cx);
            }
            opened
        })
    }

    pub fn recent_editor_files(&self) -> Vec<ResourceRef> {
        let project = self.active_project.as_ref().map(|project| &project.id);
        let visited = self
            .nav_history
            .iter()
            .rev()
            .filter_map(|entry| match entry {
                NavHistoryEntry::Editor { tab_id, .. } => tab_id.as_ref(),
                _ => None,
            });
        let tabs = self.editor_tabs.iter().rev();
        let mut files: Vec<ResourceRef> = Vec::new();
        for id in visited.chain(tabs.map(|tab| &tab.id)) {
            let tab = self.editor_tabs.iter().find(|tab| tab.id == *id);
            if let Some((owner, file)) = tab.and_then(|tab| tab.kind.project_resource())
                && project.is_some_and(|project| project == owner)
                && !file.is_untitled()
                && !files.contains(file)
            {
                files.push(file.clone());
            }
        }
        let active = self.active_editor_file().map(|(_, file)| file);
        if files.len() > 1 && files.first() == active {
            files.swap(0, 1);
        }
        files
    }

    pub fn sidebar_open(&self) -> bool {
        match self.window_mode {
            WorkbenchWindowMode::Surface => self.surface_prefs.show_labels,
            WorkbenchWindowMode::Agent | WorkbenchWindowMode::Editor => !self.sidebar_collapsed,
        }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        match self.window_mode {
            WorkbenchWindowMode::Surface => {
                let show_labels = !self.surface_prefs.show_labels;
                self.set_surface_prefs(
                    SurfacePreferences {
                        show_labels,
                        ..self.surface_prefs
                    },
                    cx,
                );
            }
            WorkbenchWindowMode::Agent | WorkbenchWindowMode::Editor => {
                self.sidebar_collapsed = !self.sidebar_collapsed;
            }
        }
        cx.notify();
    }

    pub fn prune_chat_from_history(&mut self, chat_id: &str) {
        let is_target = |e: &NavHistoryEntry| matches!(e, NavHistoryEntry::AgentChat { chat_id: id, .. } if id == chat_id);
        if self.nav_history.iter().any(is_target) {
            let mut next_cursor = self.nav_cursor;
            let mut kept: Vec<NavHistoryEntry> = Vec::with_capacity(self.nav_history.len());
            for (idx, entry) in self.nav_history.drain(..).enumerate() {
                if is_target(&entry) || kept.last() == Some(&entry) {
                    if idx <= self.nav_cursor && next_cursor > 0 {
                        next_cursor -= 1;
                    }
                    continue;
                }
                kept.push(entry);
            }
            self.nav_history = kept;
            self.nav_cursor = if self.nav_history.is_empty() {
                0
            } else {
                next_cursor.min(self.nav_history.len() - 1)
            };
        }
        if self
            .subagent_stack
            .first()
            .is_some_and(|sub| sub.parent_chat_id == chat_id)
        {
            self.subagent_stack.clear();
        }
        if self
            .editor_origin
            .as_ref()
            .is_some_and(|origin| origin.chat_id == chat_id)
        {
            self.editor_origin = None;
        }
        if self
            .return_thread
            .as_ref()
            .is_some_and(|ret| ret.chat_id == chat_id || ret.target_chat_id == chat_id)
        {
            self.return_thread = None;
        }
        self.clear_review_if_chat(chat_id);
    }

    pub fn can_navigate_back(&self) -> bool {
        (self.window_mode == WorkbenchWindowMode::Agent && !self.subagent_stack.is_empty())
            || (self.window_mode == WorkbenchWindowMode::Editor && self.editor_origin.is_some())
            || (self.nav_cursor > 0 && !self.nav_history.is_empty())
    }

    pub fn can_navigate_forward(&self) -> bool {
        self.nav_cursor + 1 < self.nav_history.len()
    }

    pub fn navigate_back(&mut self, cx: &mut Context<Self>) {
        if self.window_mode == WorkbenchWindowMode::Agent && self.pop_subagent_transcript(cx) {
            return;
        }
        if self.window_mode == WorkbenchWindowMode::Editor
            && self.return_to_origin_chat_from_editor(cx)
        {
            return;
        }
        if self.nav_cursor > 0 && !self.nav_history.is_empty() {
            self.nav_cursor -= 1;
            if let Some(target) = self.nav_history.get(self.nav_cursor).cloned() {
                self.apply_nav_entry(target, cx);
            }
        }
    }

    pub fn navigate_forward(&mut self, cx: &mut Context<Self>) {
        if self.can_navigate_forward() {
            self.nav_cursor += 1;
            if let Some(target) = self.nav_history.get(self.nav_cursor).cloned() {
                self.apply_nav_entry(target, cx);
            }
        }
    }

    fn apply_nav_entry(&mut self, entry: NavHistoryEntry, cx: &mut Context<Self>) {
        self.nav_replaying = true;
        match entry {
            NavHistoryEntry::Surface { page } => {
                self.surface_page = page;
                self.set_window_mode(WorkbenchWindowMode::Surface, cx);
            }
            NavHistoryEntry::AgentChat {
                host_id,
                project_id,
                chat_id,
            } => {
                if self.active_host_id() != host_id {
                    self.switch_host(host_id, cx);
                }
                let project_id = self
                    .strict_project_id_for_chat(&chat_id)
                    .unwrap_or(project_id);
                let same_project = self
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == project_id);
                if same_project {
                    self.reset_per_chat_transients(&chat_id);
                    self.apply_chat_focus(chat_id.clone(), cx);
                    self.mark_chat_read(&project_id, &chat_id);
                } else if self.ensure_project_active_selecting(
                    &project_id,
                    Some(chat_id.clone()),
                    cx,
                ) {
                    self.mark_chat_read(&project_id, &chat_id);
                }
                if self.window_mode != WorkbenchWindowMode::Agent {
                    self.set_window_mode(WorkbenchWindowMode::Agent, cx);
                }
            }
            NavHistoryEntry::Agent { host_id } => {
                if self.active_host_id() != host_id {
                    self.switch_host(host_id, cx);
                }
                if self.window_mode != WorkbenchWindowMode::Agent {
                    self.set_window_mode(WorkbenchWindowMode::Agent, cx);
                }
            }
            NavHistoryEntry::Editor {
                host_id,
                project_id,
                tab_id,
            } => {
                if self.active_host_id() != host_id {
                    self.switch_host(host_id, cx);
                }
                if let Some(pid) = project_id
                    && self.active_project.as_ref().is_none_or(|p| p.id != pid)
                {
                    let _ = self.ensure_project_active(&pid, cx);
                }
                if let Some(tid) = &tab_id {
                    self.use_side_of_tab(tid);
                }
                if let Some(tid) = tab_id
                    && self.editor_tabs.iter().any(|t| t.id == tid)
                {
                    self.active_editor_tab_id = Some(tid);
                    self.save_editor_tabs_soon(cx);
                    self.show_editor_code();
                }
                self.switch_window_mode_preserving_origin(WorkbenchWindowMode::Editor, cx);
            }
        }
        self.nav_replaying = false;
        cx.notify();
    }

    pub(super) fn spawn_remote_open_folder(
        &self,
        host_id: HostId,
        remote_folder: RemotePath,
        display: String,
        from_surface: bool,
        cx: &mut Context<Self>,
    ) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt.create_project_on_host(host_id, remote_folder).await;
            let _ = this.update(cx, |s, cx| {
                if s.active_host_id() != host_id {
                    return;
                }
                match res {
                    Ok(snap) => {
                        let new_pid = snap.project.as_ref().map(|p| p.id.clone());
                        s.apply_bootstrap_snapshot(snap, None);
                        if from_surface {
                            s.choose_new_thread_project(new_pid.as_deref(), cx);
                        } else if let Some(pid) = &new_pid {
                            s.refresh_repo_state(pid, RefreshReason::ProjectActivated);
                        }
                        s.push_toast(format!("Opened {display}"), false);
                    }
                    Err(err) => s.push_toast(format!("Open folder failed: {err}"), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn spawn_remote_switch_project(
        &self,
        host_id: HostId,
        pid: String,
        preferred_chat_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt.switch_project_on_host(host_id, &pid).await;
            let _ = this.update(cx, |s, cx| {
                if s.active_host_id() != host_id {
                    return;
                }
                match res {
                    Ok(snap) => {
                        s.apply_bootstrap_snapshot(snap, preferred_chat_id);
                        s.flush_pending_chat_loads(cx);
                        if !s.is_active_project_private() {
                            s.refresh_repo_state(&pid, RefreshReason::ProjectActivated);
                        }
                    }
                    Err(err) => s.push_toast(format!("Switch project failed: {err}"), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn spawn_remote_restore_archived(
        &self,
        host_id: HostId,
        undo: super::ArchivedUndo,
        cx: &mut Context<Self>,
    ) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .restore_chat_on_host(host_id, &undo.project_id, &undo.chat_id)
                .await;
            let _ = this.update(cx, |s, cx| {
                match res {
                    Ok(()) => {
                        if let HostId::Remote(iid) = host_id {
                            s.spawn_remote_resync(iid, cx);
                        }
                        s.push_toast(format!("Restored {}", undo.title), false);
                    }
                    Err(err) => s.push_toast(format!("Restore failed: {err}"), true),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

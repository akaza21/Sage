//! Workbench Back/Forward navigation history across projects, chats, rail views, Surface pages, and levels.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::SurfacePreferences;

use super::{NavHistoryEntry, SidebarRailTab, SurfacePage, WorkbenchState};

const MAX_NAV_HISTORY: usize = 64;

impl WorkbenchState {
    pub(super) fn current_nav_entry(&self) -> Option<NavHistoryEntry> {
        match self.window_mode {
            WorkbenchWindowMode::Surface => Some(NavHistoryEntry::Surface {
                page: self.surface_page,
            }),
            WorkbenchWindowMode::Editor => Some(NavHistoryEntry::Editor {
                project_id: self.active_project.as_ref().map(|p| p.id.clone()),
                tab_id: self.active_editor_tab_id.clone(),
            }),
            WorkbenchWindowMode::Agent => match (&self.active_project, &self.active_chat_id) {
                (Some(proj), Some(cid)) => Some(NavHistoryEntry::AgentChat {
                    project_id: proj.id.clone(),
                    chat_id: cid.clone(),
                    rail_tab: self.sidebar_rail_tab,
                }),
                _ => Some(NavHistoryEntry::AgentRailView {
                    rail_tab: self.sidebar_rail_tab,
                }),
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
            let opened = s.select_chat_in_project(project_id, chat_id, cx);
            if opened {
                s.set_window_mode(WorkbenchWindowMode::Agent, cx);
            }
            opened
        })
    }

    /// Switches the Agent sidebar icon-rail destination, uncollapsing the sidebar, and recording a navigation history entry.
    pub fn set_sidebar_rail_tab(&mut self, tab: SidebarRailTab, cx: &mut Context<Self>) {
        let changed =
            self.sidebar_rail_tab != tab || self.window_mode != WorkbenchWindowMode::Agent;
        self.ensure_nav_history_seeded();
        if self.window_mode != WorkbenchWindowMode::Agent {
            self.window_mode = WorkbenchWindowMode::Agent;
            self.sync_chats_with_level();
            self.persist_layout();
        }
        self.sidebar_rail_tab = tab;
        self.sidebar_collapsed = false;
        if changed {
            self.push_nav_history(NavHistoryEntry::AgentRailView { rail_tab: tab });
        }
        cx.notify();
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
                project_id,
                chat_id,
                rail_tab,
            } => {
                self.sidebar_rail_tab = rail_tab;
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
            NavHistoryEntry::AgentRailView { rail_tab } => {
                if self.window_mode != WorkbenchWindowMode::Agent {
                    self.set_window_mode(WorkbenchWindowMode::Agent, cx);
                }
                self.sidebar_rail_tab = rail_tab;
                self.sidebar_collapsed = false;
            }
            NavHistoryEntry::Editor { project_id, tab_id } => {
                if let Some(pid) = project_id
                    && self.active_project.as_ref().is_none_or(|p| p.id != pid)
                {
                    let _ = self.ensure_project_active(&pid, cx);
                }
                if let Some(tid) = tab_id
                    && self.editor_tabs.iter().any(|t| t.id == tid)
                {
                    self.active_editor_tab_id = Some(tid);
                    self.save_editor_tabs_soon(cx);
                }
                if self.window_mode != WorkbenchWindowMode::Editor {
                    self.set_window_mode(WorkbenchWindowMode::Editor, cx);
                }
            }
        }
        self.nav_replaying = false;
        cx.notify();
    }
}

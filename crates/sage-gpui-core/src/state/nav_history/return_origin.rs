use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;

use super::super::{
    EditorOriginChat, NEW_THREAD_KEY, NavHistoryEntry, SurfacePage, WorkbenchState,
};

#[derive(Debug, Clone, PartialEq)]
pub(in crate::state) struct ReturnOrigin {
    pub entry: NavHistoryEntry,
    pub surface_page: SurfacePage,
    pub editor_origin: Option<EditorOriginChat>,
}

impl WorkbenchState {
    pub(in crate::state) fn capture_return_origin(&self) -> Option<ReturnOrigin> {
        let surface_page = match self.surface_page {
            SurfacePage::Settings => SurfacePage::Now,
            other => other,
        };
        Some(ReturnOrigin {
            entry: self.current_nav_entry()?,
            surface_page,
            editor_origin: self.editor_origin.clone(),
        })
    }

    pub(in crate::state) fn restore_return_origin(
        &mut self,
        origin: ReturnOrigin,
        cx: &mut Context<Self>,
    ) {
        if self.nav_cursor > 0 && self.nav_history.get(self.nav_cursor - 1) == Some(&origin.entry) {
            self.nav_cursor -= 1;
        }
        if !matches!(origin.entry, NavHistoryEntry::Surface { .. }) {
            self.surface_page = origin.surface_page;
        }
        self.apply_nav_entry(origin.entry, cx);
        if self.window_mode == WorkbenchWindowMode::Editor && self.editor_origin.is_none() {
            self.editor_origin = origin.editor_origin;
            cx.notify();
        }
    }

    pub(in crate::state) fn inherited_project_for_new_thread(&self) -> Option<Option<String>> {
        let candidate = match self.window_mode {
            WorkbenchWindowMode::Agent => self
                .active_chat_id
                .as_deref()
                .and_then(|cid| self.strict_project_id_for_chat(cid))
                .or_else(|| self.active_project.as_ref().map(|p| p.id.clone())),
            WorkbenchWindowMode::Editor => self
                .active_editor_file()
                .map(|(pid, _)| pid.to_owned())
                .or_else(|| self.active_project.as_ref().map(|p| p.id.clone())),
            WorkbenchWindowMode::Surface => return None,
        };
        let real_project = candidate
            .filter(|id| !self.is_project_private(id) && self.projects.iter().any(|p| p.id == *id));
        Some(real_project)
    }

    pub fn new_thread_arrival_seq(&self) -> u64 {
        self.new_thread.arrival_seq
    }

    pub fn has_new_thread_return_origin(&self) -> bool {
        self.new_thread.arrival_origin.is_some()
    }

    pub fn clear_new_thread_return_origin(&mut self) {
        self.new_thread.arrival_origin = None;
    }

    pub fn return_from_new_thread_if_empty(&mut self, cx: &mut Context<Self>) -> bool {
        let on_now = self.window_mode == WorkbenchWindowMode::Surface
            && self.surface_page == SurfacePage::Now;
        if !on_now
            || self.new_thread.arrival_origin.is_none()
            || self.holds_unsent_content(NEW_THREAD_KEY)
        {
            return false;
        }
        if let Some(origin) = self.new_thread.arrival_origin.take() {
            self.restore_return_origin(origin, cx);
            return true;
        }
        false
    }
}

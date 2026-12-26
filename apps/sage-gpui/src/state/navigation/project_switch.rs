use gpui::Context;
use sage_repo_state::RefreshReason;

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
        if self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == project_id)
        {
            if let Some(mode) = window_mode {
                self.set_window_mode(mode, cx);
            }
            if record_nav {
                self.record_current_nav_entry();
            }
            cx.notify();
            return;
        }
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        let generation = self.project_switch_gen;
        let pid = project_id.to_owned();
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let pid_bg = pid.clone();
            let res = cx
                .background_executor()
                .spawn(async move { rt.switch_project(&pid_bg) })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.project_switch_gen != generation {
                    return;
                }
                match res {
                    Ok(snap) => {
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
                    Err(err) => {
                        state.push_toast(format!("Switch project failed: {err}"), true);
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
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        let generation = self.project_switch_gen;
        let pid = project_id.to_owned();
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { rt.switch_project(&pid).or_else(|_| rt.bootstrap()) })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.project_switch_gen != generation {
                    return;
                }
                match res {
                    Ok(snap) => state.apply_bootstrap_snapshot_with_cx(snap, None, cx),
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
        {
            return true;
        }
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        match self.runtime.switch_project(project_id) {
            Ok(snap) => {
                self.apply_bootstrap_snapshot_with_cx(snap, preferred_chat_id, cx);
                self.flush_pending_chat_loads(cx);
                if !self.is_active_project_private() {
                    self.refresh_repo_state(project_id, RefreshReason::ProjectActivated);
                }
                true
            }
            Err(err) => {
                self.push_toast(format!("Switch project failed: {err}"), true);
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
}

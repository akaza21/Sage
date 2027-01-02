//! Draft lifecycle: empty-draft reuse (`Ctrl+N`), Settings Default Agent seeding,
//! and project attachment that always keeps the active draft selected.

#[path = "draft_defaults.rs"]
mod defaults;

use gpui::Context;
use sage_repo_state::RefreshReason;
use sage_workbench_store::NewChatDefaults;

pub use self::defaults::{
    eligible_default_harnesses, is_default_harness_eligible, is_reusable_empty_rail_draft,
    resolve_default_agent_harness, resolve_default_model_for_harness,
};
use super::{DRAFT_CHAT_KEY, WorkbenchState};

impl WorkbenchState {
    pub fn new_chat_defaults_for(&self, harness_id: &str) -> NewChatDefaults {
        let existing = self.runtime.settings().new_chat_defaults().ok();
        let models = match self.cached_models_for_harness(harness_id) {
            [] => self
                .runtime
                .known_models_for_harness(self.active_host_id(), harness_id),
            cached => cached.to_vec(),
        };
        let is_active = self.selected_harness_id.as_deref() == Some(harness_id);
        let active_model = self.selected_model_id.as_deref().filter(|_| is_active);
        let (model_id, effort) =
            resolve_default_model_for_harness(existing.as_ref(), harness_id, &models, active_model);
        NewChatDefaults {
            harness_id: Some(harness_id.to_owned()),
            model_id,
            effort,
        }
    }

    pub(super) fn apply_new_chat_defaults_to_chat(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(sel) = self.resolve_new_chat_default_selection() else {
            return;
        };
        let _ = self.runtime.settings().clear_chat_draft_access(chat_id);
        let hid = sel.harness_id.clone();
        self.insert_chat_selection(chat_id.to_owned(), sel.clone());
        self.access_memory.step_downs.remove(chat_id);
        if let Some(mode) = sel.access_mode {
            self.remember_unpicked(chat_id, mode);
        }
        if self.active_chat_id.as_deref() == Some(chat_id) {
            self.selected_harness_id = sel.harness_id;
            self.selected_model_id = sel.model_id;
            self.selected_effort = sel.effort;
            self.selected_access_mode = sel.access_mode;
        }
        if let Some(hid) = hid
            && self.cached_models_for_harness(&hid).is_empty()
            && !sage_acp_core::known_harness_spec(&hid)
                .is_some_and(|spec| spec.usage_probe_on_demand_only)
            && self
                .models_auto_attempted
                .insert((self.active_host_id(), hid.clone()))
        {
            self.request_harness_models_async(hid, cx);
        }
    }

    pub(super) fn is_unstarted_draft_chat(&self, chat_id: &str) -> bool {
        if self.pending_sends.contains_key(chat_id) || self.pending_send_turns.contains_key(chat_id)
        {
            return false;
        }
        if let Some(loaded) = self.chat_pages.get(chat_id) {
            return loaded.view.turns.is_empty() && loaded.page.turns.as_slice().is_empty();
        }
        self.all_chat_containers()
            .flat_map(|p| p.rail_chats.iter())
            .find(|c| c.id == chat_id)
            .is_some_and(is_reusable_empty_rail_draft)
    }

    pub(super) fn belongs_to_a_thread(&self, project_id: &str, chat_id: &str) -> bool {
        let host_id = self.active_host_id();
        if host_id.is_local() {
            let main_chat =
                sage_workbench_store::main_chat_of(self.runtime.database(), project_id, chat_id);
            return !matches!(main_chat, Ok(None));
        }
        let rows = self.thread_list().rows().iter();
        let mut others = rows.filter(|row| {
            let thread = &row.thread;
            row.host_id == host_id && thread.project_id == project_id && thread.thread_id != chat_id
        });
        others.any(|row| !row.ever_loaded || row.chat_ids.iter().any(|id| id == chat_id))
    }

    fn find_reusable_empty_private_draft(&self) -> Option<(String, String)> {
        let mut best: Option<((bool, i64), String, String)> = None;
        for proj in &self.unscoped_chats {
            for chat in &proj.rail_chats {
                if self.done_chat_ids.contains(&chat.id)
                    || !is_reusable_empty_rail_draft(chat)
                    || self.pending_sends.contains_key(&chat.id)
                    || self.pending_send_turns.contains_key(&chat.id)
                    || self.chat_pages.get(&chat.id).is_some_and(|l| {
                        !l.view.turns.is_empty() || !l.page.sessions.as_slice().is_empty()
                    })
                    || self.belongs_to_a_thread(&proj.id, &chat.id)
                {
                    continue;
                }
                let score = (
                    self.holds_unsent_content(&chat.id),
                    chat.updated_at.unwrap_or(0),
                );
                if best.as_ref().is_none_or(|(s, _, _)| score >= *s) {
                    best = Some((score, proj.id.clone(), chat.id.clone()));
                }
            }
        }
        best.map(|(_, pid, cid)| (pid, cid))
    }

    /// Creates a projectless-by-default `New chat` (switching to Agent mode, reusing
    /// the unstarted private chat, first one with unsent text, and honoring Settings Default Agent).
    pub fn create_projectless_new_chat(&mut self, cx: &mut Context<Self>) {
        self.record_one_nav_step(|s| {
            s.open_projectless_new_chat(cx);
            s.set_window_mode(sage_domain::chat::WorkbenchWindowMode::Agent, cx);
        });
    }

    fn open_projectless_new_chat(&mut self, cx: &mut Context<Self>) {
        let open_blank_chat = self
            .active_project
            .as_ref()
            .zip(self.active_chat_id.clone())
            .filter(|(project, cid)| {
                self.is_active_project_private()
                    && self.is_unstarted_draft_chat(cid)
                    && !self.belongs_to_a_thread(&project.id, cid)
            })
            .map(|(_, cid)| cid);
        let reusable = match open_blank_chat {
            Some(cid) => Some((None, cid)),
            None => self
                .find_reusable_empty_private_draft()
                .map(|(pid, cid)| (Some(pid), cid)),
        };
        if let Some((pid_to_open, cid)) = reusable {
            self.subagent_stack.clear();
            self.return_thread = None;
            let has_content = self.holds_unsent_content(&cid);
            self.seed_chat_selection_from_page(&cid);
            let own_choice = self.unsent_agent(&cid).filter(|own| {
                has_content || (pid_to_open.is_none() && own.selection.access_mode.is_some())
            });
            if let Some(pid) = pid_to_open {
                let draft_tabs = if self.active_chat_id.is_none() {
                    self.browser_tabs_of_draft()
                } else {
                    Vec::new()
                };
                if self.select_chat_in_project(&pid, cid.clone(), cx) {
                    self.give_browser_tabs(draft_tabs, &cid, &pid);
                }
            }
            if !has_content {
                self.move_unsent_content_to(&cid);
            }
            match own_choice {
                Some(own) => self.restore_unsent_agent(&cid, own),
                None => self.apply_new_chat_defaults_to_chat(&cid, cx),
            }
            self.request_composer_focus();
            cx.notify();
            return;
        }
        let from_draft = self.active_chat_id.is_none() || self.holds_unsent_content(DRAFT_CHAT_KEY);
        let tabs = self.browser_tabs_of_draft();
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            self.subagent_stack.clear();
            self.return_thread = None;
            self.spawn_remote_chat_creation(host_id, None, from_draft, cx);
            cx.notify();
            return;
        }
        match self.runtime.create_chat_for_host(host_id, None, None) {
            Ok(chat_id) => {
                self.subagent_stack.clear();
                self.return_thread = None;
                let created = self.finish_created_chat(from_draft, tabs, chat_id, cx);
                self.apply_new_chat_defaults_to_chat(&created, cx);
                self.request_composer_focus();
            }
            Err(err) => self.push_toast(
                format!("Could not start a chat: {}", err.public_message()),
                true,
            ),
        }
        cx.notify();
    }

    /// Attaches an unstarted draft chat to `target_project_id`, ALWAYS keeping the draft active
    /// instead of jumping into an existing chat in `target_project_id`.
    pub fn attach_active_chat_to_project(
        &mut self,
        target_project_id: &str,
        cx: &mut Context<Self>,
    ) {
        let target = target_project_id.to_owned();
        if self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == target_project_id)
            && !self.is_active_project_private()
        {
            self.refresh_repo_state(&target, RefreshReason::ProjectActivated);
            cx.notify();
            return;
        }

        let Some(cid) = self.active_chat_id.clone() else {
            let draft = self.unsent_agent(DRAFT_CHAT_KEY);
            let picked = draft.filter(|agent| !agent.is_access_unpicked);
            let chosen = picked.and_then(|agent| agent.selection.access_mode);
            if let Some(chat_id) = self.create_chat_in_project(target_project_id, cx) {
                if chosen.is_some() {
                    self.select_access_mode_for_chat(&chat_id, chosen, cx);
                }
                self.refresh_repo_state(&target, RefreshReason::ProjectActivated);
            }
            return;
        };

        let is_unstarted = self.is_unstarted_draft_chat(&cid);
        let has_no_sessions = self
            .chat_pages
            .get(&cid)
            .is_none_or(|l| l.page.sessions.as_slice().is_empty());
        let private_container_pid = self
            .unscoped_chats
            .iter()
            .find(|u| u.rail_chats.iter().any(|c| c.id == cid))
            .map(|u| u.id.clone());

        let host_id = self.active_host_id();
        if host_id.is_remote() {
            let src = private_container_pid.or_else(|| self.project_id_for_chat(&cid));
            if let Some(src_pid) = src.filter(|s| s != target_project_id)
                && (is_unstarted || has_no_sessions)
            {
                return self.spawn_remote_attach_chat(host_id, src_pid, target, cid, cx);
            }
            if self.ensure_project_active(target_project_id, cx) {
                self.refresh_repo_state(&target, RefreshReason::ProjectActivated);
                cx.notify();
            }
            return;
        }

        if let Some(priv_pid) = private_container_pid.as_deref().filter(|_| !is_unstarted) {
            let name = self.projects.iter().find(|p| p.id == target_project_id);
            let name = name.map_or_else(String::new, |project| project.name.clone());
            return self.move_thread(priv_pid, target_project_id, &name, &cid, cx);
        }

        if let Some(priv_pid) = private_container_pid.as_deref() {
            if self.active_project.as_ref().map(|p| p.id.as_str()) != Some(priv_pid) {
                let _ = self.runtime.switch_project_for_host(host_id, priv_pid);
            }
            match self
                .runtime
                .set_private_chat_project(&cid, Some(target_project_id))
            {
                Ok(()) => {
                    let _ = self
                        .runtime
                        .settings()
                        .clear_agent_chat_split(target_project_id);
                    self.split_chats = None;
                    self.move_browser_tabs(&cid, &cid, target_project_id);
                    self.chat_pages.remove(&cid);
                    self.reload_bootstrap_selecting(Some(cid.clone()));
                    if self.active_project.as_ref().map(|p| p.id.as_str())
                        != Some(target_project_id)
                    {
                        self.select_chat_in_project(target_project_id, cid.clone(), cx);
                    } else {
                        self.mark_chat_read(&target, &cid);
                    }
                    self.refresh_repo_state(&target, RefreshReason::ProjectActivated);
                    cx.notify();
                    return;
                }
                Err(err) if !is_unstarted => {
                    self.push_toast(
                        format!("Could not attach chat to project: {}", err.public_message()),
                        true,
                    );
                    cx.notify();
                    return;
                }
                Err(_) => {}
            }
        }

        if is_unstarted
            && has_no_sessions
            && private_container_pid.is_none()
            && let Some(src_pid) = self.project_id_for_chat(&cid)
            && src_pid != target_project_id
            && self
                .runtime
                .move_chat_for_host(host_id, &src_pid, target_project_id, &cid)
                .is_ok()
        {
            self.clear_project_split_if_contains(&src_pid, &cid);
            self.move_browser_tabs(&cid, &cid, target_project_id);
            self.chat_pages.remove(&cid);
            self.reload_bootstrap_selecting(Some(cid.clone()));
            self.select_chat_in_project(target_project_id, cid, cx);
            self.refresh_repo_state(&target, RefreshReason::ProjectActivated);
            cx.notify();
            return;
        }

        if is_unstarted {
            let priv_pid = private_container_pid.as_deref();
            return self.migrate_unstarted_draft_to_project(&cid, priv_pid, target_project_id, cx);
        }
        if self.ensure_project_active(target_project_id, cx) {
            self.refresh_repo_state(&target, RefreshReason::ProjectActivated);
            cx.notify();
        }
    }

    fn migrate_unstarted_draft_to_project(
        &mut self,
        old_cid: &str,
        old_private_pid: Option<&str>,
        target_project_id: &str,
        cx: &mut Context<Self>,
    ) {
        let draft_text = self.composer_drafts.remove(old_cid);
        let attachments = self.composer_attachments.remove(old_cid);
        let chips = self.composer_context_chips.remove(old_cid);
        let agent = self.unsent_agent(old_cid);
        self.chat_selections.remove(old_cid);
        let Some(new_cid) = self.create_chat_in_project(target_project_id, cx) else {
            if let Some(text) = draft_text {
                self.composer_drafts.insert(old_cid.to_owned(), text);
            }
            if let Some(agent) = agent {
                self.restore_unsent_agent(old_cid, agent);
            }
            return;
        };
        self.move_browser_tabs(old_cid, &new_cid, target_project_id);
        if let Some(text) = draft_text.filter(|t| !t.is_empty()) {
            self.composer_drafts.insert(new_cid.clone(), text);
        }
        if self.composer_plan_modes.get(old_cid) == Some(&true) {
            self.set_plan_mode(old_cid, false);
            self.set_plan_mode(&new_cid, true);
        }
        if let Some(atts) = attachments.filter(|a| !a.is_empty()) {
            self.composer_attachments.insert(new_cid.clone(), atts);
        }
        if let Some(c) = chips.filter(|c| !c.is_empty()) {
            self.composer_context_chips.insert(new_cid.clone(), c);
        }
        if let Some(agent) = agent {
            self.carry_access_step_down(old_cid, &new_cid);
            self.restore_unsent_agent(&new_cid, agent);
            self.sync_active_selection_fields();
        }
        if let Some(priv_pid) = old_private_pid {
            self.archive_left_draft(priv_pid, old_cid, cx);
            self.purge_chat_ephemeral_state(old_cid, cx);
            self.reload_bootstrap_selecting(Some(new_cid));
        }
        self.refresh_repo_state(target_project_id, RefreshReason::ProjectActivated);
        cx.notify();
    }

    fn archive_left_draft(&self, project_id: &str, chat_id: &str, cx: &mut Context<Self>) {
        let (runtime, host_id) = (self.runtime.clone(), self.active_host_id());
        if host_id.is_local() {
            let _ = runtime.archive_chat(project_id, chat_id);
            return;
        }
        let (project_id, chat_id) = (project_id.to_owned(), chat_id.to_owned());
        cx.spawn(async move |this, cx| {
            let archived = runtime
                .archive_chat_on_host(host_id, &project_id, &chat_id)
                .await;
            if archived.is_ok() {
                let _ = this.update(cx, |state, cx| state.reread_threads(host_id, cx));
            }
        })
        .detach();
    }

    /// Detaches from a project into a fresh projectless draft ("Don't work in a project").
    pub fn detach_to_projectless_chat(&mut self, cx: &mut Context<Self>) {
        if self.is_active_project_private() {
            return;
        }
        self.create_projectless_new_chat(cx);
    }
}

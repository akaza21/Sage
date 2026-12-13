//! Draft lifecycle: empty-draft reuse (`Ctrl+N`), Settings Default Agent seeding,
//! and project attachment that always keeps the active draft selected.

use gpui::Context;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::AgentRailChat;

use super::{ChatComposerSelection, DRAFT_CHAT_KEY, WorkbenchState};

/// Pure helper selecting the Settings Default Agent when configured and available.
pub fn resolve_default_agent_harness<'a>(
    default_harness_id: Option<&str>,
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
) -> Option<&'a HarnessDefinition> {
    let target = default_harness_id
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    harnesses.iter().find(|h| {
        h.id == target
            && h.install_state != "notInstalled"
            && !disabled_harnesses.iter().any(|d| d == &h.id)
    })
}

/// Pure helper identifying an untouched placeholder `"New chat"` draft that can be reused.
pub fn is_reusable_empty_rail_draft(chat: &AgentRailChat) -> bool {
    chat.finished_at.is_none()
        && chat.last_binding_id.is_none()
        && crate::shell::display_chat_title(&chat.title) == "New chat"
}

impl WorkbenchState {
    pub(super) fn resolve_new_chat_default_selection(&self) -> Option<ChatComposerSelection> {
        let defaults = self.runtime.settings().new_chat_defaults().ok()?;
        let harness = resolve_default_agent_harness(
            defaults.harness_id.as_deref(),
            &self.harnesses,
            &self.disabled_harnesses,
        )?;
        let hid = harness.id.clone();
        let cached = self.cached_models_for_harness(&hid);
        let model_id = defaults
            .model_id
            .filter(|m| !m.trim().is_empty())
            .or_else(|| {
                if !cached.is_empty() {
                    ModelOption::launched(cached, None).map(|m| m.id.clone())
                } else {
                    let known = self.runtime.known_models_for_harness(&hid);
                    ModelOption::launched(&known, None).map(|m| m.id.clone())
                }
            });
        Some(ChatComposerSelection {
            harness_id: Some(hid),
            model_id,
            effort: defaults.effort.filter(|e| !e.trim().is_empty()),
            access_mode: None,
        })
    }

    pub(super) fn apply_new_chat_defaults_to_chat(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(sel) = self.resolve_new_chat_default_selection() else {
            return;
        };
        let hid = sel.harness_id.clone();
        self.insert_chat_selection(chat_id.to_owned(), sel.clone());
        if self.active_chat_id.as_deref() == Some(chat_id) {
            self.selected_harness_id = sel.harness_id;
            self.selected_model_id = sel.model_id;
            self.selected_effort = sel.effort;
            self.selected_access_mode = sel.access_mode;
        }
        if let Some(hid) = hid
            && self.cached_models_for_harness(&hid).is_empty()
        {
            self.request_harness_models_async(hid, cx);
        }
    }

    fn is_unstarted_draft_chat(&self, chat_id: &str) -> bool {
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

    fn find_reusable_empty_private_draft(&self) -> Option<(String, String)> {
        let mut best: Option<(i64, String, String)> = None;
        for proj in &self.unscoped_chats {
            for chat in &proj.rail_chats {
                if self.done_chat_ids.contains(&chat.id) || !is_reusable_empty_rail_draft(chat) {
                    continue;
                }
                if self.pending_sends.contains_key(&chat.id)
                    || self.pending_send_turns.contains_key(&chat.id)
                {
                    continue;
                }
                if self.chat_pages.get(&chat.id).is_some_and(|l| {
                    !l.view.turns.is_empty() || !l.page.sessions.as_slice().is_empty()
                }) {
                    continue;
                }
                if self
                    .composer_drafts
                    .get(&chat.id)
                    .is_some_and(|d| !d.trim().is_empty())
                {
                    continue;
                }
                let score = chat.updated_at.unwrap_or(0);
                if best.as_ref().is_none_or(|(s, _, _)| score >= *s) {
                    best = Some((score, proj.id.clone(), chat.id.clone()));
                }
            }
        }
        best.map(|(_, pid, cid)| (pid, cid))
    }

    /// Creates a projectless-by-default `New chat` (switching to Agent mode, reusing
    /// any existing untouched empty private draft, and honoring Settings Default Agent).
    pub fn create_projectless_new_chat(&mut self, cx: &mut Context<Self>) {
        if self.window_mode != sage_domain::chat::WorkbenchWindowMode::Agent {
            self.set_window_mode(sage_domain::chat::WorkbenchWindowMode::Agent, cx);
        }
        if self.is_active_project_private()
            && let Some(cid) = self.active_chat_id.clone()
            && self.is_unstarted_draft_chat(&cid)
        {
            self.active_subagent = None;
            self.return_thread = None;
            if !self.chat_selections.contains_key(&cid) {
                self.apply_new_chat_defaults_to_chat(&cid, cx);
            }
            cx.notify();
            return;
        }
        if let Some((pid, cid)) = self.find_reusable_empty_private_draft() {
            self.active_subagent = None;
            self.return_thread = None;
            self.select_chat_in_project(&pid, cid.clone(), cx);
            self.apply_new_chat_defaults_to_chat(&cid, cx);
            cx.notify();
            return;
        }
        let from_draft = self.active_chat_id.is_none();
        match self.runtime.create_private_chat() {
            Ok(chat_id) => {
                self.active_subagent = None;
                self.return_thread = None;
                self.finish_created_chat(from_draft, chat_id, cx);
            }
            Err(err) => {
                self.push_toast(format!("New chat failed: {err}"), true);
                cx.notify();
            }
        }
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
            self.refresh_active_repositories_async(target, cx);
            cx.notify();
            return;
        }

        let Some(cid) = self.active_chat_id.clone() else {
            if self.create_chat_in_project(target_project_id, cx).is_some() {
                self.refresh_active_repositories_async(target, cx);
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

        if is_unstarted
            && has_no_sessions
            && let Some(priv_pid) = private_container_pid.as_deref()
        {
            if self.active_project.as_ref().map(|p| p.id.as_str()) != Some(priv_pid) {
                let _ = self.runtime.switch_project(priv_pid);
            }
            if self
                .runtime
                .set_private_chat_project(&cid, Some(target_project_id))
                .is_ok()
            {
                self.reload_bootstrap_selecting(Some(cid.clone()));
                if self.active_project.as_ref().map(|p| p.id.as_str()) != Some(target_project_id) {
                    self.select_chat_in_project(target_project_id, cid.clone(), cx);
                } else {
                    self.mark_chat_read(&target, &cid);
                }
                self.refresh_active_repositories_async(target, cx);
                cx.notify();
                return;
            }
        }

        if is_unstarted
            && has_no_sessions
            && private_container_pid.is_none()
            && let Some(src_pid) = self.project_id_for_chat(&cid)
            && src_pid != target_project_id
            && self
                .runtime
                .move_chat(&src_pid, target_project_id, &cid)
                .is_ok()
        {
            self.clear_project_split_if_contains(&src_pid, &cid);
            self.reload_bootstrap_selecting(Some(cid.clone()));
            self.select_chat_in_project(target_project_id, cid, cx);
            self.refresh_active_repositories_async(target, cx);
            cx.notify();
            return;
        }

        if is_unstarted {
            self.migrate_unstarted_draft_to_project(
                &cid,
                private_container_pid.as_deref(),
                target_project_id,
                cx,
            );
            return;
        }

        if self.ensure_project_active(target_project_id, cx) {
            self.refresh_active_repositories_async(target, cx);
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
        let plan_mode = self.composer_plan_modes.remove(old_cid);
        let attachments = self.composer_attachments.remove(old_cid);
        let chips = self.composer_context_chips.remove(old_cid);
        let selection = self.chat_selections.remove(old_cid);
        let old_key = old_cid.to_owned();

        let Some(new_cid) = self.create_chat_in_project(target_project_id, cx) else {
            if let Some(text) = draft_text {
                self.composer_drafts.insert(old_key.clone(), text);
            }
            if let Some(sel) = selection {
                self.insert_chat_selection(old_key, sel);
            }
            return;
        };

        if let Some(text) = draft_text.filter(|t| !t.is_empty()) {
            self.composer_drafts.insert(new_cid.clone(), text);
        }
        if let Some(true) = plan_mode {
            self.composer_plan_modes.insert(new_cid.clone(), true);
        }
        if let Some(atts) = attachments.filter(|a| !a.is_empty()) {
            self.composer_attachments.insert(new_cid.clone(), atts);
        }
        if let Some(c) = chips.filter(|c| !c.is_empty()) {
            self.composer_context_chips.insert(new_cid.clone(), c);
        }
        if let Some(sel) = selection {
            self.insert_chat_selection(new_cid.clone(), sel);
            self.sync_active_selection_fields();
        }
        if let Some(priv_pid) = old_private_pid {
            let _ = self.runtime.archive_chat(priv_pid, old_cid);
            self.purge_chat_ephemeral_state(old_cid);
            self.reload_bootstrap_selecting(Some(new_cid));
        }
        self.composer_drafts.remove(DRAFT_CHAT_KEY);
        self.refresh_active_repositories_async(target_project_id.to_owned(), cx);
        cx.notify();
    }

    /// Detaches from a project into a fresh projectless draft ("Don't work in a project").
    pub fn detach_to_projectless_chat(&mut self, cx: &mut Context<Self>) {
        if self.is_active_project_private() {
            return;
        }
        self.create_projectless_new_chat(cx);
    }
}

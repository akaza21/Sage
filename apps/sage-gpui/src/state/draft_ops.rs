//! Draft lifecycle: empty-draft reuse (`Ctrl+N`), Settings Default Agent seeding,
//! and project attachment that always keeps the active draft selected.

use gpui::Context;
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason, ModelOption};
use sage_domain::project::AgentRailChat;
use sage_repo_state::RefreshReason;
use sage_workbench_store::{NewChatDefaults, SideChatStore as _};

use super::{DRAFT_CHAT_KEY, WorkbenchState};

/// True when `harness` is visible, enabled, installed/usable, and eligible as a Default Agent.
pub fn is_default_harness_eligible(
    harness: &HarnessDefinition,
    disabled_harnesses: &[String],
) -> bool {
    if harness.unavailable_reason == Some(HarnessUnavailableReason::BindingMissing)
        || harness.source == "development"
        || disabled_harnesses.iter().any(|id| id == &harness.id)
    {
        return false;
    }
    let usable = matches!(harness.install_state.as_str(), "available" | "detecting")
        || harness.version_checking;
    usable && (harness.brand.is_some() || harness.source == "custom")
}

/// Returns enabled, installed/usable harnesses sorted alphabetically by display name.
pub fn eligible_default_harnesses<'a>(
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
) -> Vec<&'a HarnessDefinition> {
    let mut items: Vec<&HarnessDefinition> = harnesses
        .iter()
        .filter(|h| is_default_harness_eligible(h, disabled_harnesses))
        .collect();
    items.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    items
}

/// Single canonical Default Agent resolver shared by Settings (`Harnesses`, `Chats`) and `Ctrl+N`:
/// uses `default_harness_id` when installed and enabled; otherwise falls back consistently to the
/// first eligible installed harness (never returning `None` while an installed harness exists).
pub fn resolve_default_agent_harness<'a>(
    default_harness_id: Option<&str>,
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
) -> Option<&'a HarnessDefinition> {
    let eligible = eligible_default_harnesses(harnesses, disabled_harnesses);
    if let Some(target) = default_harness_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some(found) = eligible.iter().find(|h| h.id == target)
    {
        return Some(*found);
    }
    eligible.into_iter().next()
}

/// Preserves an existing default `model_id` / `effort` when it belongs to `target_harness_id`
/// instead of blindly wiping `NewChatDefaults.model_id` on `"Make default"`.
pub fn resolve_default_model_for_harness(
    existing: Option<&NewChatDefaults>,
    target_harness_id: &str,
    target_models: &[ModelOption],
    active_model_for_target: Option<&str>,
) -> (Option<String>, Option<String>) {
    let named = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    let same_harness = existing.is_some_and(|d| d.harness_id.as_deref() == Some(target_harness_id));
    let is_known =
        |id: &String| target_models.is_empty() || target_models.iter().any(|m| m.id == *id);
    let model_id = existing
        .filter(|_| same_harness || !target_models.is_empty())
        .and_then(|d| named(d.model_id.as_deref()?))
        .filter(is_known)
        .or_else(|| named(active_model_for_target?).filter(is_known))
        .or_else(|| ModelOption::launched(target_models, None).map(|m| m.id.clone()));
    let model = target_models
        .iter()
        .find(|m| Some(&m.id) == model_id.as_ref());
    let effort = existing
        .filter(|_| same_harness)
        .and_then(|d| named(d.effort.as_deref()?))
        .filter(|effort| {
            target_models.is_empty() || model.is_some_and(|model| model.lists_effort(effort))
        });
    (model_id, effort)
}

/// Pure helper identifying an untouched placeholder `"New chat"` draft that can be reused.
pub fn is_reusable_empty_rail_draft(chat: &AgentRailChat) -> bool {
    chat.finished_at.is_none()
        && chat.last_binding_id.is_none()
        && crate::shell::display_chat_title(&chat.title) == "New chat"
}

impl WorkbenchState {
    pub fn new_chat_defaults_for(&self, harness_id: &str) -> NewChatDefaults {
        let existing = self.runtime.settings().new_chat_defaults().ok();
        let models = match self.cached_models_for_harness(harness_id) {
            [] => self.runtime.known_models_for_harness(harness_id),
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
            && self.models_auto_attempted.insert(hid.clone())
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
        let main_chat = self.runtime.database().main_chat_of(project_id, chat_id);
        !matches!(main_chat, Ok(None))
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
            let own_choice =
                self.chat_selections.get(&cid).cloned().filter(|sel| {
                    has_content || (pid_to_open.is_none() && sel.access_mode.is_some())
                });
            if let Some(pid) = pid_to_open {
                self.select_chat_in_project(&pid, cid.clone(), cx);
            }
            if !has_content {
                self.move_unsent_content_to(&cid);
            }
            match own_choice {
                Some(sel) => self.insert_chat_selection(cid, sel),
                None => self.apply_new_chat_defaults_to_chat(&cid, cx),
            }
            self.request_composer_focus();
            cx.notify();
            return;
        }
        let from_draft = self.active_chat_id.is_none() || self.holds_unsent_content(DRAFT_CHAT_KEY);
        let tabs = self.browser_tabs_of_draft();
        match self.runtime.create_private_chat() {
            Ok(chat_id) => {
                self.subagent_stack.clear();
                self.return_thread = None;
                let created = self.finish_created_chat(from_draft, tabs, chat_id, cx);
                self.apply_new_chat_defaults_to_chat(&created, cx);
                self.request_composer_focus();
            }
            Err(err) => self.push_toast(format!("New chat failed: {err}"), true),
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
            let chosen = (self.chat_selections.get(DRAFT_CHAT_KEY)).and_then(|sel| sel.access_mode);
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

        if let Some(priv_pid) = private_container_pid.as_deref() {
            if self.active_project.as_ref().map(|p| p.id.as_str()) != Some(priv_pid) {
                let _ = self.runtime.switch_project(priv_pid);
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
                Err(err) => {
                    if !is_unstarted {
                        self.push_toast(format!("Couldn't attach chat to project: {err}"), true);
                        cx.notify();
                        return;
                    }
                }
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
            self.move_browser_tabs(&cid, &cid, target_project_id);
            self.chat_pages.remove(&cid);
            self.reload_bootstrap_selecting(Some(cid.clone()));
            self.select_chat_in_project(target_project_id, cid, cx);
            self.refresh_repo_state(&target, RefreshReason::ProjectActivated);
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
        if let Some(sel) = selection {
            self.insert_chat_selection(new_cid.clone(), sel);
            self.carry_access_step_down(old_cid, &new_cid);
            self.sync_active_selection_fields();
        }
        if let Some(priv_pid) = old_private_pid {
            let _ = self.runtime.archive_chat(priv_pid, old_cid);
            self.purge_chat_ephemeral_state(old_cid, cx);
            self.reload_bootstrap_selecting(Some(new_cid));
        }
        self.refresh_repo_state(target_project_id, RefreshReason::ProjectActivated);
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

//! Canonical chat creation, prompt dispatch, auto-pin, and per-chat send snapshot tracking.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::pending_send::DraftArrival;
use super::{DRAFT_CHAT_KEY, PendingSendSnapshot, UnsentPrompt, WorkbenchState};

impl WorkbenchState {
    /// Resolves the owning project ID from authoritative SQLite rail membership first,
    /// falling back to the cached chat page (e.g. archived/subagent) without falling back to `active_project`.
    pub fn strict_project_id_for_chat(&self, chat_id: &str) -> Option<String> {
        self.all_chat_containers()
            .find(|p| p.rail_chats.iter().any(|c| c.id == chat_id))
            .map(|p| p.id.clone())
            .or_else(|| {
                self.chat_pages
                    .get(chat_id)
                    .map(|p| p.view.project_id.as_str().to_owned())
            })
    }

    pub fn chat_title(&self, chat_id: &str) -> Option<&str> {
        let loaded = self.chat_pages.get(chat_id);
        let rail = self.all_chat_containers().flat_map(|p| p.rail_chats.iter());
        rail.filter(|c| c.id == chat_id)
            .map(|c| c.title.as_str())
            .chain(loaded.map(|loaded| loaded.page.title.as_str()))
            .find(|title| crate::shell::display_chat_title(title) != "New chat")
    }

    pub fn project_id_for_chat(&self, chat_id: &str) -> Option<String> {
        self.strict_project_id_for_chat(chat_id)
            .or_else(|| self.active_project.as_ref().map(|p| p.id.clone()))
    }

    pub fn selected_harness(&self) -> Option<&HarnessDefinition> {
        self.selected_harness_id
            .as_deref()
            .and_then(|id| self.harnesses.iter().find(|h| h.id == id))
            .or_else(|| self.harnesses.first())
    }

    /// True while a chat either has a live turn OR an in-flight cold-start dispatch.
    pub fn is_chat_busy(&self, chat_id: &str) -> bool {
        self.pending_sends.contains_key(chat_id)
            || self.pending_send_turns.contains_key(chat_id)
            || self.has_live_turn(chat_id)
    }

    pub(super) fn has_live_turn(&self, chat_id: &str) -> bool {
        self.chat_pages
            .get(chat_id)
            .is_some_and(|l| l.view.cancellable_turn_id.is_some())
            && !self.runtime.holds_sends(chat_id)
    }

    /// Reconciles `selected_harness_id`, `selected_model_id`, and `selected_effort` without
    /// dropping a persisted or user-selected harness while startup discovery/version probes run.
    pub(super) fn sync_selected_harness_and_model(
        &mut self,
        preferred: Option<(String, Option<String>, Option<String>)>,
    ) {
        let (pref_harness, pref_model, pref_effort) = match preferred {
            Some((h, m, e)) => (Some(h), m, e),
            None => (None, None, None),
        };
        let any_available = self
            .harnesses
            .iter()
            .any(|h| h.install_state == "available");
        let usable_or_pending = |h: &HarnessDefinition| {
            h.install_state == "available"
                || h.install_state == "detecting"
                || h.version_checking
                || !any_available
        };
        if self.selected_harness_id.is_none()
            && let Some(pref) = pref_harness.as_deref()
            && self
                .harnesses
                .iter()
                .any(|h| h.id == pref && usable_or_pending(h))
        {
            self.selected_harness_id = Some(pref.to_owned());
        }
        let current_ok = self.selected_harness_id.as_deref().is_some_and(|id| {
            self.harnesses
                .iter()
                .any(|h| h.id == id && usable_or_pending(h))
        });
        if !current_ok {
            let any_pending = self
                .harnesses
                .iter()
                .any(|h| h.install_state == "detecting" || h.version_checking);
            let next_id = pref_harness
                .as_ref()
                .filter(|id| {
                    self.harnesses
                        .iter()
                        .any(|h| h.id == **id && usable_or_pending(h))
                })
                .cloned()
                .or_else(|| {
                    self.harnesses
                        .iter()
                        .find(|h| h.install_state == "available")
                        .map(|h| h.id.clone())
                })
                .or_else(|| {
                    if any_pending {
                        self.selected_harness_id.clone()
                    } else {
                        self.harnesses.first().map(|h| h.id.clone())
                    }
                });
            if next_id != self.selected_harness_id {
                self.selected_harness_id = next_id.clone();
                self.selected_model_id = None;
                self.selected_effort = None;
                if let Some(prev_mode) = self.selected_access_mode {
                    let target = next_id
                        .as_deref()
                        .and_then(|id| self.harnesses.iter().find(|h| h.id == id));
                    let outcome =
                        super::composer::resolve_harness_switch_access_mode(prev_mode, target);
                    self.selected_access_mode = Some(outcome.resolved_mode);
                }
            }
        }
        if self.selected_model_id.is_none() {
            if pref_harness.as_deref() == self.selected_harness_id.as_deref()
                && pref_model.is_some()
            {
                self.selected_model_id = pref_model;
                if self.selected_effort.is_none() {
                    self.selected_effort = pref_effort;
                }
            } else if let Some(h) = self
                .selected_harness_id
                .as_deref()
                .and_then(|id| self.harnesses.iter().find(|h| h.id == id))
                && h.install_state == "available"
            {
                let hid = h.id.clone();
                let cached = self.cached_models_for_harness(&hid);
                if !cached.is_empty() {
                    self.selected_model_id =
                        ModelOption::launched(cached, None).map(|m| m.id.clone());
                } else {
                    let known = self.runtime.known_models_for_harness(&hid);
                    if !known.is_empty() {
                        self.selected_model_id =
                            ModelOption::launched(&known, None).map(|m| m.id.clone());
                        self.cache_harness_models(hid, known);
                    }
                }
            }
        }
    }

    pub(super) fn holds_unsent_content(&self, chat_key: &str) -> bool {
        !self.typed_text(chat_key).trim().is_empty()
            || !self.attachments_for(chat_key).is_empty()
            || !self.context_chips_for(chat_key).is_empty()
    }

    pub(super) fn move_unsent_content_to(&mut self, chat_id: &str) -> bool {
        let chat = || chat_id.to_owned();
        if self.composer_plan_modes.get(DRAFT_CHAT_KEY) == Some(&true) {
            self.set_plan_mode(DRAFT_CHAT_KEY, false);
            self.set_plan_mode(chat_id, true);
        }
        if let Some(text) = self.composer_drafts.remove(DRAFT_CHAT_KEY) {
            self.composer_drafts.insert(chat(), text);
        }
        if let Some(attachments) = self.composer_attachments.remove(DRAFT_CHAT_KEY) {
            self.composer_attachments.insert(chat(), attachments);
        }
        if let Some(chips) = self.composer_context_chips.remove(DRAFT_CHAT_KEY) {
            self.composer_context_chips.insert(chat(), chips);
        }
        let Some(selection) = self.chat_selections.remove(DRAFT_CHAT_KEY) else {
            return false;
        };
        self.insert_chat_selection(chat(), selection);
        self.carry_access_step_down(DRAFT_CHAT_KEY, &chat());
        true
    }

    pub(crate) fn take_chat_of_draft(&mut self) -> Option<String> {
        self.async_refresh.chat_of_draft.take()
    }

    pub(super) fn finish_created_chat(
        &mut self,
        from_draft: bool,
        draft_tabs: Vec<u64>,
        chat_id: String,
        cx: &mut Context<Self>,
    ) -> String {
        if from_draft {
            self.async_refresh
                .chat_of_draft
                .get_or_insert_with(|| chat_id.clone());
        }
        let had_draft_sel = from_draft && self.move_unsent_content_to(&chat_id);
        self.reload_bootstrap_selecting(Some(chat_id.clone()));
        self.set_window_mode(WorkbenchWindowMode::Agent, cx);
        self.select_chat(chat_id.clone(), cx);
        if !had_draft_sel {
            self.apply_new_chat_defaults_to_chat(&chat_id, cx);
        }
        if let Some(project) = self.active_project.as_ref().map(|p| p.id.clone()) {
            self.give_browser_tabs(draft_tabs, &chat_id, &project);
        }
        chat_id
    }

    /// Single canonical chat-creation helper (switches project if needed, enters Agent mode).
    pub fn create_chat_in_project(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let from_draft = self.active_chat_id.is_none();
        let tabs = self.browser_tabs_of_draft();
        if !self.ensure_project_active(project_id, cx) {
            return None;
        }
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            self.spawn_remote_chat_creation(host_id, Some(project_id.to_owned()), from_draft, cx);
            return None;
        }
        self.create_local_chat_sync(host_id, Some(project_id), from_draft, tabs, cx)
    }

    /// Creates a standalone chat without requiring a registered user project folder.
    pub fn create_private_chat(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let from_draft = self.active_chat_id.is_none();
        let tabs = self.browser_tabs_of_draft();
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            self.spawn_remote_chat_creation(host_id, None, from_draft, cx);
            return None;
        }
        self.create_local_chat_sync(host_id, None, from_draft, tabs, cx)
    }

    fn create_local_chat_sync(
        &mut self,
        host_id: sage_host_protocol::id::HostId,
        project_id: Option<&str>,
        from_draft: bool,
        draft_tabs: Vec<u64>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        match self.runtime.create_chat_for_host(host_id, project_id, None) {
            Ok(chat_id) => Some(self.finish_created_chat(from_draft, draft_tabs, chat_id, cx)),
            Err(err) => {
                self.push_toast(
                    format!("Could not create chat. {}", err.public_message()),
                    true,
                );
                cx.notify();
                None
            }
        }
    }

    /// Idempotently pins `chat_id` when `sidebar_auto_pin` is enabled and updates local rail state.
    pub fn apply_auto_pin_if_enabled(&mut self, project_id: &str, chat_id: &str) {
        if !self.sidebar_auto_pin {
            return;
        }
        let host_id = self.host_id_for_chat(chat_id);
        if let Ok(changed) = self
            .runtime
            .ensure_chat_pinned_for_host(host_id, project_id, chat_id)
        {
            if let Some(chat) = self
                .projects
                .iter_mut()
                .chain(self.unscoped_chats.iter_mut())
                .find(|p| p.id == project_id)
                .and_then(|p| p.rail_chats.iter_mut().find(|c| c.id == chat_id))
            {
                chat.pinned = true;
            }
            if changed {
                self.rail_revision = self.rail_revision.wrapping_add(1);
            }
        }
    }

    pub(super) fn resolve_dispatch_binding(
        &mut self,
        chat_key: &str,
        preferred_harness_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let host_id = self.host_id_for_chat(chat_key);
        let chats_own = preferred_harness_id.is_some() || host_id != self.active_host_id();
        let harness = self
            .harness_of_chat(chat_key, preferred_harness_id)
            .filter(|harness| !chats_own || Some(harness.id.as_str()) == preferred_harness_id)
            .cloned();
        let Some(harness) = harness else {
            let msg = if chats_own {
                let host = self.host_display_name(&host_id);
                format!(
                    "The agent of this chat is not available on {host}. Open the chat to choose another one."
                )
            } else {
                "Choose an available harness before sending.".to_owned()
            };
            self.push_toast(msg.clone(), true);
            cx.notify();
            return Err(msg);
        };
        if harness.install_state != "available" {
            let msg = format!("{} is currently unavailable.", harness.name);
            self.push_toast(msg.clone(), true);
            cx.notify();
            return Err(msg);
        }
        harness.binding_id.ok_or_else(|| {
            let msg = format!("{} has no active runtime binding.", harness.name);
            self.push_toast(msg.clone(), true);
            cx.notify();
            msg
        })
    }

    /// Single canonical prompt dispatch path used by Composer, Queued drain, and RightPane Ask.
    pub fn dispatch_prompt_to_chat(
        &mut self,
        target_chat_id: Option<String>,
        prompt: String,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let key = target_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY);
        let plan_mode = plan_mode || self.composer_plan_modes.get(key) == Some(&true);
        self.dispatch_prompt_with_snapshot(
            target_chat_id,
            prompt.clone(),
            plan_mode,
            Vec::new(),
            None,
            cx,
        )
    }

    /// Dispatches a prompt using the target chat's own per-chat harness/model/effort/access
    /// selection and retains `snapshot` so async `SendFailed` restores raw draft & images intact.
    pub fn dispatch_prompt_with_snapshot(
        &mut self,
        target_chat_id: Option<String>,
        prompt: String,
        plan_mode: bool,
        images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
        snapshot: Option<PendingSendSnapshot>,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let lookup_key = target_chat_id
            .as_deref()
            .unwrap_or(DRAFT_CHAT_KEY)
            .to_owned();
        self.last_send_errors.remove(&lookup_key);
        self.last_send_errors.remove(DRAFT_CHAT_KEY);
        if self.pending_sends.contains_key(&lookup_key)
            || self.pending_send_turns.contains_key(&lookup_key)
        {
            let msg = "Starting session; wait a moment before sending again.".to_owned();
            self.push_toast(msg.clone(), false);
            cx.notify();
            return Err(msg);
        }
        let sends_the_box = snapshot.as_ref().is_some_and(|s| !s.raw_draft.is_empty());
        let snap = snapshot.unwrap_or_else(|| PendingSendSnapshot {
            raw_draft: prompt.clone(),
            attachments: Vec::new(),
            chips: Vec::new(),
        });
        let Some(chat_id) = target_chat_id else {
            let pid = self
                .active_project
                .as_ref()
                .map(|p| p.id.clone())
                .filter(|_| !self.is_active_project_private());
            let unsent = UnsentPrompt {
                prompt,
                plan_mode,
                images,
                snapshot: snap,
            };
            let sent = self.dispatch_unsent(unsent, pid, DraftArrival::ActiveDraft, cx);
            if sends_the_box && sent.is_ok() {
                self.composer_drafts.remove(DRAFT_CHAT_KEY);
            }
            return sent;
        };
        self.seed_chat_selection_from_page(&chat_id);
        let sel = self.selection_for_chat(&chat_id);
        let binding_id = self.resolve_dispatch_binding(&chat_id, sel.harness_id.as_deref(), cx)?;
        let Some(project_id) = self.project_id_for_chat(&chat_id) else {
            let msg = "Open a project folder before sending a prompt.".to_owned();
            self.push_toast(msg.clone(), true);
            cx.notify();
            return Err(msg);
        };
        let access_mode = self.turn_access_mode_for(&chat_id, plan_mode);
        self.apply_auto_pin_async(&project_id, &chat_id, cx);
        let pending_turn = self.build_pending_send_turn(&chat_id, &prompt, &snap);
        if sends_the_box {
            self.composer_drafts.remove(&chat_id);
        }
        self.insert_pending_send(chat_id.clone(), snap, pending_turn);
        self.mark_sending(&chat_id, None);
        self.send_when_marked(crate::runtime::SendPromptRequest {
            project_id,
            chat_id: chat_id.clone(),
            binding_id,
            model_id: sel.model_id,
            effort: sel.effort,
            access_mode,
            prompt_text: prompt,
            images,
        });
        cx.notify();
        Ok(chat_id)
    }
}

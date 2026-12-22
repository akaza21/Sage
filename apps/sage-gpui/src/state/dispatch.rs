//! Canonical chat creation, prompt dispatch, auto-pin, and per-chat send snapshot tracking.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::pending_send::{DraftArrival, DraftSendRequest};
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
        loaded
            .map(|loaded| loaded.page.title.as_str())
            .into_iter()
            .chain(rail.filter(|c| c.id == chat_id).map(|c| c.title.as_str()))
            .find(|title| !title.trim().is_empty())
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
            || self
                .chat_pages
                .get(chat_id)
                .is_some_and(|l| l.view.cancellable_turn_id.is_some())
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
                    let (admitted, name) = next_id
                        .as_deref()
                        .and_then(|id| self.harnesses.iter().find(|h| h.id == id))
                        .map(|h| (h.access_modes.as_slice(), h.name.as_str()))
                        .unwrap_or((&[], ""));
                    let outcome = super::composer::resolve_harness_switch_access_mode(
                        prev_mode, admitted, name,
                    );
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

    pub(super) fn finish_created_chat(
        &mut self,
        from_draft: bool,
        chat_id: String,
        cx: &mut Context<Self>,
    ) -> String {
        if from_draft {
            if let Some(plan) = self.composer_plan_modes.remove(DRAFT_CHAT_KEY)
                && plan
            {
                self.composer_plan_modes.insert(chat_id.clone(), true);
            }
            if let Some(draft) = self.composer_drafts.remove(DRAFT_CHAT_KEY)
                && !draft.is_empty()
            {
                self.composer_drafts.insert(chat_id.clone(), draft);
            }
            if let Some(atts) = self.composer_attachments.remove(DRAFT_CHAT_KEY)
                && !atts.is_empty()
            {
                self.composer_attachments.insert(chat_id.clone(), atts);
            }
            if let Some(chips) = self.composer_context_chips.remove(DRAFT_CHAT_KEY)
                && !chips.is_empty()
            {
                self.composer_context_chips.insert(chat_id.clone(), chips);
            }
        }
        let had_draft_sel = from_draft
            && if let Some(sel) = self.chat_selections.remove(DRAFT_CHAT_KEY) {
                self.insert_chat_selection(chat_id.clone(), sel);
                true
            } else {
                false
            };
        self.reload_bootstrap_selecting(Some(chat_id.clone()));
        self.set_window_mode(WorkbenchWindowMode::Agent, cx);
        self.select_chat(chat_id.clone(), cx);
        if !had_draft_sel {
            self.apply_new_chat_defaults_to_chat(&chat_id, cx);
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
        if !self.ensure_project_active(project_id, cx) {
            return None;
        }
        match self.runtime.create_chat(project_id) {
            Ok(chat_id) => Some(self.finish_created_chat(from_draft, chat_id, cx)),
            Err(err) => {
                self.push_toast(format!("Could not create chat: {err}"), true);
                cx.notify();
                None
            }
        }
    }

    /// Creates a standalone chat without requiring a registered user project folder.
    pub fn create_private_chat(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let from_draft = self.active_chat_id.is_none();
        match self.runtime.create_private_chat() {
            Ok(chat_id) => Some(self.finish_created_chat(from_draft, chat_id, cx)),
            Err(err) => {
                self.push_toast(format!("Could not create chat: {err}"), true);
                cx.notify();
                None
            }
        }
    }

    pub fn create_chat_in_active_project(&mut self, cx: &mut Context<Self>) -> Option<String> {
        if self.is_active_project_private() {
            return self.create_private_chat(cx);
        }
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            return self.create_private_chat(cx);
        };
        self.create_chat_in_project(&project_id, cx)
    }

    /// Idempotently pins `chat_id` when `sidebar_auto_pin` is enabled and updates local rail state.
    pub fn apply_auto_pin_if_enabled(&mut self, project_id: &str, chat_id: &str) {
        if !self.sidebar_auto_pin {
            return;
        }
        if let Ok(changed) = self.runtime.ensure_chat_pinned(project_id, chat_id) {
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
        preferred_harness_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let harness = preferred_harness_id
            .and_then(|id| self.harnesses.iter().find(|h| h.id == id))
            .or_else(|| self.selected_harness())
            .cloned();
        let Some(harness) = harness else {
            let msg = "Choose an available harness before sending.".to_owned();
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
        self.dispatch_prompt_with_snapshot(
            target_chat_id,
            prompt.clone(),
            plan_mode,
            Vec::new(),
            None,
            cx,
        )
    }

    pub(super) fn dispatch_unsent(
        &mut self,
        unsent: UnsentPrompt,
        target_project_id: Option<String>,
        arrival: DraftArrival,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let UnsentPrompt {
            prompt,
            plan_mode,
            images,
            snapshot,
        } = unsent;
        let draft_key = arrival.draft_key();
        let selection = self.selection_for_chat(draft_key);
        let binding_id = self.resolve_dispatch_binding(selection.harness_id.as_deref(), cx)?;
        let access_mode = self.effective_access_mode_for(draft_key, plan_mode);
        let turn = self.build_pending_send_turn(draft_key, &prompt, &snapshot);
        let client_intent_id = turn.client_intent_id.clone();
        let pending_key = match arrival {
            DraftArrival::ActiveDraft => draft_key.to_owned(),
            _ => client_intent_id.clone(),
        };
        self.composer_drafts.remove(draft_key);
        self.insert_pending_send(pending_key.clone(), snapshot, turn);
        let auto_pin = self.sidebar_auto_pin;
        self.spawn_draft_chat_send(
            DraftSendRequest {
                prompt,
                images,
                binding_id,
                selection,
                access_mode,
                plan_mode,
                target_project_id,
                auto_pin,
                client_intent_id,
                pending_key: pending_key.clone(),
                arrival,
            },
            cx,
        );
        cx.notify();
        Ok(pending_key)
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
        let snap = snapshot.unwrap_or_else(|| PendingSendSnapshot {
            raw_draft: prompt.clone(),
            attachments: Vec::new(),
            chips: Vec::new(),
        });
        let Some(chat_id) = target_chat_id else {
            let project_id = self
                .active_project
                .as_ref()
                .map(|project| project.id.clone())
                .filter(|_| !self.is_active_project_private());
            let unsent = UnsentPrompt {
                prompt,
                plan_mode,
                images,
                snapshot: snap,
            };
            return self.dispatch_unsent(unsent, project_id, DraftArrival::ActiveDraft, cx);
        };
        let sel = self.selection_for_chat(&chat_id);
        let binding_id = self.resolve_dispatch_binding(sel.harness_id.as_deref(), cx)?;
        let Some(project_id) = self.project_id_for_chat(&chat_id) else {
            let msg = "Open a project folder before sending a prompt.".to_owned();
            self.push_toast(msg.clone(), true);
            cx.notify();
            return Err(msg);
        };
        let access_mode = self.effective_access_mode_for(&chat_id, plan_mode);
        self.apply_auto_pin_async(&project_id, &chat_id, cx);
        let pending_turn = self.build_pending_send_turn(&chat_id, &prompt, &snap);
        self.composer_drafts.remove(DRAFT_CHAT_KEY);
        self.composer_drafts.remove(&chat_id);
        self.insert_pending_send(chat_id.clone(), snap, pending_turn);
        self.runtime
            .send_prompt_async(crate::runtime::SendPromptRequest {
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

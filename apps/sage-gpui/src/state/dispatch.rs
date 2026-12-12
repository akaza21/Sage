//! Canonical chat creation, prompt dispatch, auto-pin, queued prompt draining, and turn cancel.

use gpui::Context;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::ItemContent;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::WorkbenchState;

impl WorkbenchState {
    pub fn project_id_for_chat(&self, chat_id: &str) -> Option<String> {
        self.all_chat_containers()
            .find(|p| p.rail_chats.iter().any(|c| c.id == chat_id))
            .map(|p| p.id.clone())
            .or_else(|| self.active_project.as_ref().map(|p| p.id.clone()))
    }

    pub fn selected_harness(&self) -> Option<&HarnessDefinition> {
        self.selected_harness_id
            .as_deref()
            .and_then(|id| self.harnesses.iter().find(|h| h.id == id))
            .or_else(|| self.harnesses.first())
    }

    /// Reconciles `selected_harness_id` and `selected_model_id` without dropping a persisted
    /// or user-selected harness while startup discovery/version probes are still pending,
    /// and never pairs a model from one harness with a different selected harness.
    pub(super) fn sync_selected_harness_and_model(
        &mut self,
        preferred: Option<(String, Option<String>)>,
    ) {
        let (pref_harness, pref_model) = match preferred {
            Some((h, m)) => (Some(h), m),
            None => (None, None),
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
                self.selected_harness_id = next_id;
                self.selected_model_id = None;
                self.selected_effort = None;
                if self.selected_access_mode
                    == Some(sage_acp_protocol::access_mode::SessionAccessMode::FullAccess)
                {
                    self.selected_access_mode = None;
                }
            }
        }
        if self.selected_model_id.is_none() {
            if pref_harness.as_deref() == self.selected_harness_id.as_deref()
                && pref_model.is_some()
            {
                self.selected_model_id = pref_model;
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

    /// Single canonical chat-creation helper (switches project if needed, enters Agent mode).
    pub fn create_chat_in_project(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if !self.ensure_project_active(project_id, cx) {
            return None;
        }
        match self.runtime.create_chat(project_id) {
            Ok(chat_id) => {
                self.reload_bootstrap();
                self.set_window_mode(WorkbenchWindowMode::Agent, cx);
                self.select_chat(chat_id.clone(), cx);
                Some(chat_id)
            }
            Err(err) => {
                self.push_toast(format!("Could not create chat: {err}"), true);
                cx.notify();
                None
            }
        }
    }

    /// Creates a standalone chat without requiring a registered user project folder.
    pub fn create_private_chat(&mut self, cx: &mut Context<Self>) -> Option<String> {
        match self.runtime.create_private_chat() {
            Ok(chat_id) => {
                self.reload_bootstrap();
                self.set_window_mode(WorkbenchWindowMode::Agent, cx);
                self.select_chat(chat_id.clone(), cx);
                Some(chat_id)
            }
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

    /// Single canonical prompt dispatch path used by Composer, Queued drain, and RightPane Ask.
    pub fn dispatch_prompt_to_chat(
        &mut self,
        target_chat_id: Option<String>,
        prompt: String,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let Some(harness) = self.selected_harness() else {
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
        let Some(binding_id) = harness.binding_id.clone() else {
            let msg = format!("{} has no active runtime binding.", harness.name);
            self.push_toast(msg.clone(), true);
            cx.notify();
            return Err(msg);
        };
        let (project_id, chat_id) = match target_chat_id {
            Some(cid) => {
                let Some(pid) = self.project_id_for_chat(&cid) else {
                    let msg = "Open a project folder before sending a prompt.".to_owned();
                    self.push_toast(msg.clone(), true);
                    cx.notify();
                    return Err(msg);
                };
                (pid, cid)
            }
            None => {
                let Some(cid) = self.create_chat_in_active_project(cx) else {
                    return Err("Could not create chat.".to_owned());
                };
                let Some(pid) = self.project_id_for_chat(&cid) else {
                    return Err("Open a project folder before sending a prompt.".to_owned());
                };
                (pid, cid)
            }
        };
        let mode = self.effective_access_mode(plan_mode);
        let model_id = self.selected_model_id.clone();
        let effort = self.selected_effort.clone();
        self.apply_auto_pin_if_enabled(&project_id, &chat_id);
        self.runtime
            .send_prompt_async(crate::runtime::SendPromptRequest {
                project_id,
                chat_id: chat_id.clone(),
                binding_id,
                model_id,
                effort,
                access_mode: mode,
                prompt_text: prompt,
            });
        cx.notify();
        Ok(chat_id)
    }

    pub fn send_queued_now(
        &mut self,
        chat_id: &str,
        queue_id: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_running = self
            .chat_pages
            .get(chat_id)
            .is_some_and(|l| l.view.cancellable_turn_id.is_some());
        if is_running {
            self.push_toast(
                "Stop or wait for the current turn before sending now.",
                true,
            );
            cx.notify();
            return false;
        }
        let Some(text) = self
            .queued_prompts
            .get(chat_id)
            .and_then(|list| list.iter().find(|q| q.id == queue_id))
            .map(|q| q.text.clone())
        else {
            return false;
        };
        if self
            .dispatch_prompt_to_chat(Some(chat_id.to_owned()), text, false, cx)
            .is_ok()
        {
            self.remove_queued_prompt(chat_id, queue_id, cx);
            true
        } else {
            false
        }
    }

    pub(super) fn drain_queued_prompt_if_idle(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let idle = self.chat_pages.get(chat_id).is_some_and(|l| {
            let has_pending_approval = l.page.turns.as_slice().iter().any(|turn| {
                turn.items.as_slice().iter().any(|item| {
                    matches!(
                        item.content,
                        ItemContent::PermissionRequest {
                            state: ServerRequestState::Received | ServerRequestState::Asked,
                            ..
                        }
                    )
                })
            });
            l.view.cancellable_turn_id.is_none() && !has_pending_approval
        });
        if !idle {
            return;
        }
        let Some(front) = self
            .queued_prompts
            .get(chat_id)
            .and_then(|list| list.first())
            .cloned()
        else {
            return;
        };
        if self
            .dispatch_prompt_to_chat(Some(chat_id.to_owned()), front.text, false, cx)
            .is_ok()
        {
            self.remove_queued_prompt(chat_id, front.id, cx);
        }
    }

    pub fn cancel_turn_for_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(project_id) = self.project_id_for_chat(chat_id) else {
            return;
        };
        let Some(loaded) = self.chat_pages.get(chat_id) else {
            return;
        };
        let (Some(turn_id), Some(session_id)) = (
            loaded.view.cancellable_turn_id.as_ref(),
            loaded.page.current_session_id.as_ref(),
        ) else {
            return;
        };
        let binding_id = loaded
            .page
            .sessions
            .as_slice()
            .iter()
            .find(|se| se.id == *session_id)
            .map(|se| se.binding_id.as_str().to_owned())
            .or_else(|| self.selected_harness().and_then(|h| h.binding_id.clone()));
        let Some(binding_id) = binding_id else {
            self.push_toast("Cannot cancel turn: missing runtime binding.", true);
            cx.notify();
            return;
        };
        if let Err(err) = self.runtime.cancel_turn(
            &project_id,
            chat_id,
            session_id.as_str(),
            turn_id.as_str(),
            &binding_id,
        ) {
            self.push_toast(format!("Cancel failed: {err}"), true);
        }
        cx.notify();
    }
}

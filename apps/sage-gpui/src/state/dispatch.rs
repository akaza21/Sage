//! Canonical chat creation, prompt dispatch, auto-pin, queued prompt draining, and turn cancel.

use gpui::Context;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::ItemContent;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessDefinition;

use super::{WorkbenchState, access_mode_from_key};

impl WorkbenchState {
    pub fn project_id_for_chat(&self, chat_id: &str) -> Option<String> {
        self.projects
            .iter()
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

    /// Single canonical chat-creation helper (switches project if needed, enters Agent mode).
    pub fn create_chat_in_project(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let same_project = self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == project_id);
        if !same_project {
            match self.runtime.switch_project(project_id) {
                Ok(_) => self.reload_bootstrap(),
                Err(err) => {
                    self.push_toast(format!("Switch project failed: {err}"), true);
                    cx.notify();
                    return None;
                }
            }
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

    pub fn create_chat_in_active_project(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            self.push_toast("Open a project folder before creating a chat.", true);
            cx.notify();
            return None;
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
        let mode = if plan_mode {
            SessionAccessMode::Plan
        } else {
            access_mode_from_key(&self.selected_access_mode)
        };
        let model_id = self.selected_model_id.clone();
        self.apply_auto_pin_if_enabled(&project_id, &chat_id);
        self.runtime.send_prompt_async(
            project_id,
            chat_id.clone(),
            binding_id,
            model_id,
            mode,
            prompt,
        );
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

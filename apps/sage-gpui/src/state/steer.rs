//! Default active-turn steering, queued prompt draining, and active turn cancellation.

use gpui::Context;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::ItemContent;

use super::{QueuedPrompt, WorkbenchState};

impl WorkbenchState {
    pub(super) fn try_steer_queued_entry(&mut self, chat_id: &str, queue_id: u64) {
        let Some(project_id) = self.project_id_for_chat(chat_id) else {
            return;
        };
        let steer_meta = self.chat_pages.get(chat_id).and_then(|loaded| {
            let turn_id = loaded
                .view
                .cancellable_turn_id
                .as_ref()?
                .as_str()
                .to_owned();
            let sid = loaded.page.current_session_id.as_ref()?;
            let session = loaded
                .page
                .sessions
                .as_slice()
                .iter()
                .find(|s| &s.id == sid)?;
            if !session.capabilities.active_turn_steer {
                return None;
            }
            Some((
                sid.as_str().to_owned(),
                turn_id,
                session.binding_id.as_str().to_owned(),
            ))
        });
        let Some((session_id, turn_id, binding_id)) = steer_meta else {
            return;
        };
        let Some(item) = self
            .queued_prompts
            .get_mut(chat_id)
            .and_then(|list| list.iter_mut().find(|q| q.id == queue_id))
        else {
            return;
        };
        item.steering = true;
        self.runtime
            .steer_turn_async(crate::runtime::SteerTurnRequest {
                project_id,
                chat_id: chat_id.to_owned(),
                session_id,
                turn_id,
                binding_id,
                queue_id,
                prompt_text: item.text.clone(),
                images: item.images.clone(),
            });
    }

    fn dispatch_queued_entry(
        &mut self,
        chat_id: String,
        queued: &QueuedPrompt,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let binding_id = self.resolve_dispatch_binding(queued.harness_id.as_deref(), cx)?;
        let Some(project_id) = self.project_id_for_chat(&chat_id) else {
            let msg = "Open a project folder before sending a prompt.".to_owned();
            self.push_toast(msg.clone(), true);
            cx.notify();
            return Err(msg);
        };
        let access_mode = queued.access_mode;
        self.apply_auto_pin_if_enabled(&project_id, &chat_id);
        self.runtime
            .send_prompt_async(crate::runtime::SendPromptRequest {
                project_id,
                chat_id: chat_id.clone(),
                binding_id,
                model_id: queued.model_id.clone(),
                effort: queued.effort.clone(),
                access_mode,
                prompt_text: queued.text.clone(),
                images: queued.images.clone(),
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
        let Some(queued) = self
            .queued_prompts
            .get(chat_id)
            .and_then(|list| list.iter().find(|q| q.id == queue_id))
            .cloned()
        else {
            return false;
        };
        if self
            .dispatch_queued_entry(chat_id.to_owned(), &queued, cx)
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
            .filter(|q| !q.steering)
            .cloned()
        else {
            return;
        };
        if self
            .dispatch_queued_entry(chat_id.to_owned(), &front, cx)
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

    pub(super) fn record_failed_send_draft(
        &mut self,
        chat_id: String,
        prompt: String,
        error: String,
    ) {
        if let Some(existing) = self.restored_drafts.get_mut(&chat_id) {
            if !existing.trim().is_empty() && !prompt.trim().is_empty() {
                existing.push_str("\n\n");
            }
            existing.push_str(&prompt);
        } else {
            if self.restored_drafts.len() >= 16
                && let Some(evict) = self.restored_drafts.keys().next().cloned()
            {
                self.restored_drafts.remove(&evict);
            }
            self.restored_drafts.insert(chat_id, prompt);
        }
        self.push_toast(error, true);
    }
}

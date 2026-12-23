//! Default active-turn steering, queued prompt draining, and non-blocking turn cancellation.

use gpui::Context;
use sage_acp_protocol::lifecycle::{ServerRequestState, TurnState};
use sage_acp_store::ItemContent;

use super::{PendingSendSnapshot, QueuedPrompt, WorkbenchState};

impl WorkbenchState {
    pub(super) fn try_steer_queued_entry(&mut self, chat_id: &str, queue_id: u64) {
        if !self.has_live_turn(chat_id) {
            return;
        }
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
            let session_model = session.model_id.as_ref().map(|m| m.as_str().to_owned());
            Some((
                sid.as_str().to_owned(),
                turn_id,
                session.binding_id.as_str().to_owned(),
                session_model,
            ))
        });
        let Some((session_id, turn_id, binding_id, session_model)) = steer_meta else {
            return;
        };
        let item_snapshot = self
            .queued_prompts
            .get(chat_id)
            .and_then(|list| list.iter().find(|q| q.id == queue_id))
            .cloned();
        let Some(item) = item_snapshot else {
            return;
        };
        // Only steer directly into the running turn if the queued entry did not override
        // harness, model, or Plan mode; otherwise keep it queued for turn-end dispatch.
        if item.plan_mode {
            return;
        }
        if let Some(req_hid) = item.harness_id.as_deref() {
            let req_bid = self
                .harnesses
                .iter()
                .find(|h| h.id == req_hid)
                .and_then(|h| h.binding_id.as_deref());
            if let Some(rb) = req_bid
                && !crate::runtime::same_binding(rb, &binding_id)
            {
                return;
            }
        }
        if let (Some(req_mid), Some(cur_mid)) = (item.model_id.as_deref(), session_model.as_deref())
            && req_mid != cur_mid
        {
            return;
        }
        if let Some(entry) = self
            .queued_prompts
            .get_mut(chat_id)
            .and_then(|list| list.iter_mut().find(|q| q.id == queue_id))
        {
            entry.steering = true;
        }
        self.runtime
            .steer_turn_async(crate::runtime::SteerTurnRequest {
                project_id,
                chat_id: chat_id.to_owned(),
                session_id,
                turn_id,
                binding_id,
                queue_id,
                prompt_text: item.text,
                images: item.images,
            });
    }

    pub(super) fn steer_when_declined(
        &mut self,
        chat_id: String,
        queue_id: u64,
        declined: Vec<tokio::sync::oneshot::Receiver<bool>>,
        cx: &mut Context<Self>,
    ) {
        let is_first = (self.queued_prompts.get(&chat_id))
            .is_some_and(|queue| queue.first().is_some_and(|first| first.id == queue_id));
        if !is_first {
            return;
        }
        if declined.is_empty() {
            self.try_steer_queued_entry(&chat_id, queue_id);
            return;
        }
        cx.spawn(async move |this, cx| {
            for answer in declined {
                if answer.await != Ok(true) {
                    return;
                }
            }
            let _ = this.update(cx, |state, cx| {
                state.try_steer_queued_entry(&chat_id, queue_id);
                cx.notify();
            });
        })
        .detach();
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
        self.apply_auto_pin_if_enabled(&project_id, &chat_id);
        self.pending_sends.insert(
            chat_id.clone(),
            PendingSendSnapshot {
                raw_draft: queued.text.clone(),
                attachments: Vec::new(),
                chips: Vec::new(),
            },
        );
        self.runtime
            .send_prompt_async(crate::runtime::SendPromptRequest {
                project_id,
                chat_id: chat_id.clone(),
                binding_id,
                model_id: queued.model_id.clone(),
                effort: queued.effort.clone(),
                access_mode: queued.access_mode,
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
        if self.is_chat_busy(chat_id) {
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
        if self.pending_sends.contains_key(chat_id) {
            return;
        }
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
            let stopped_or_failed = l.page.turns.as_slice().first().is_some_and(|t| {
                matches!(
                    t.state,
                    TurnState::Cancelled | TurnState::Failed | TurnState::DeliveryUnknown
                )
            });
            l.view.cancellable_turn_id.is_none() && !has_pending_approval && !stopped_or_failed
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

    /// Drains queued prompts for a non-visible chat whose background turn just completed.
    pub(super) fn drain_background_queued_chat(
        &mut self,
        project_id: &str,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(front) = self
            .queued_prompts
            .get(chat_id)
            .and_then(|list| list.first())
            .filter(|q| !q.steering)
            .cloned()
        else {
            return;
        };
        let Ok(page) = self.runtime.load_chat_page(project_id, chat_id) else {
            return;
        };
        let latest = page.turns.as_slice().first();
        let completed_ok = latest.is_some_and(|t| t.state == TurnState::Completed);
        if completed_ok
            && self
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
            .or_else(|| {
                self.harness_for_chat(chat_id)
                    .and_then(|h| h.binding_id.clone())
            });
        let Some(binding_id) = binding_id else {
            self.push_toast("Cannot cancel turn: missing runtime binding.", true);
            cx.notify();
            return;
        };
        self.runtime.cancel_turn_async(
            project_id.clone(),
            chat_id.to_owned(),
            session_id.as_str().to_owned(),
            turn_id.as_str().to_owned(),
            binding_id,
        );
        self.mark_chat_read(&project_id, chat_id);
        cx.notify();
    }

    pub(super) fn merge_restored_draft(&mut self, chat_id: String, restore_text: String) {
        if restore_text.trim().is_empty() {
            return;
        }
        if let Some(existing) = self.restored_drafts.get_mut(&chat_id) {
            if !existing.trim().is_empty() {
                existing.push_str("\n\n");
            }
            existing.push_str(&restore_text);
        } else {
            if self.restored_drafts.len() >= 16
                && let Some(evict) = self.restored_drafts.keys().next().cloned()
            {
                self.restored_drafts.remove(&evict);
            }
            self.restored_drafts.insert(chat_id, restore_text);
        }
    }

    pub(super) fn record_failed_send_draft(
        &mut self,
        chat_id: String,
        prompt: String,
        error: String,
    ) {
        let restore_text = if let Some(snap) = self.pending_sends.remove(&chat_id) {
            if !snap.attachments.is_empty() {
                self.composer_attachments
                    .entry(chat_id.clone())
                    .or_default()
                    .extend(snap.attachments);
            }
            if !snap.chips.is_empty() {
                self.composer_context_chips
                    .entry(chat_id.clone())
                    .or_default()
                    .extend(snap.chips);
            }
            snap.raw_draft
        } else {
            prompt
        };
        self.merge_restored_draft(chat_id.clone(), restore_text);
        if !self.last_send_errors.contains_key(&chat_id)
            && self.last_send_errors.len() >= 16
            && let Some(evict) = self.last_send_errors.keys().next().cloned()
        {
            self.last_send_errors.remove(&evict);
        }
        self.last_send_errors.insert(chat_id, error.clone());
        self.push_toast(error, true);
    }
}

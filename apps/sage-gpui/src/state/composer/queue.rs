use gpui::Context;
use sage_acp_protocol::intent::ImageMediaType;

use super::retain_nonempty;
use crate::state::{MAX_QUEUED_CHATS, MAX_QUEUED_PROMPTS, QueuedPrompt, WorkbenchState};

impl WorkbenchState {
    pub fn queue_prompt(&mut self, chat_id: &str, text: String, cx: &mut Context<Self>) -> bool {
        self.queue_prompt_with_plan(chat_id, text, false, cx)
    }

    pub fn queue_comment(
        &mut self,
        chat_id: &str,
        text: String,
        name: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_read_at_once = self.is_read_at_once(chat_id, &text, false, None);
        let declines = !text.starts_with('/') && self.open_targets(chat_id).next().is_some();
        let queued = self.queue_prompt(chat_id, text, cx);
        if queued {
            let (sent, to) = if is_read_at_once {
                ("Sent", "to")
            } else {
                ("Queued", "for active")
            };
            let declined = if declines {
                " The open request is declined."
            } else {
                ""
            };
            self.push_toast(format!("{sent} {name} {to} chat.{declined}"), false);
        }
        queued
    }

    pub fn queue_prompt_with_plan(
        &mut self,
        chat_id: &str,
        text: String,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.queue_in_place(chat_id, text, plan_mode, Vec::new(), None, cx)
    }

    pub fn queue_prompt_with_plan_and_images(
        &mut self,
        chat_id: &str,
        text: String,
        plan_mode: bool,
        images: Vec<(ImageMediaType, Vec<u8>)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let place = self.edited_place(chat_id);
        let queued = self.queue_in_place(chat_id, text, plan_mode, images, place, cx);
        if queued {
            self.async_refresh.unsent.edited_places.remove(chat_id);
        }
        queued
    }

    fn queue_in_place(
        &mut self,
        chat_id: &str,
        text: String,
        plan_mode: bool,
        images: Vec<(ImageMediaType, Vec<u8>)>,
        place: Option<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        let follows_up = !text.trim_start().starts_with('/');
        let queued = self.enqueue_prompt(chat_id, text, plan_mode, images, place, cx);
        let Some(queue_id) = queued else {
            return false;
        };
        if follows_up {
            let declined = self.decline_open_requests(chat_id, cx);
            self.steer_when_declined(chat_id.to_owned(), queue_id, declined, cx);
        }
        true
    }

    pub(in crate::state) fn enqueue_prompt(
        &mut self,
        chat_id: &str,
        text: String,
        plan_mode: bool,
        images: Vec<(ImageMediaType, Vec<u8>)>,
        place: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if !self.queued_prompts.contains_key(chat_id)
            && self.queued_prompts.len() >= MAX_QUEUED_CHATS
        {
            self.reject_draft_toast("Too many chats have queued messages.", cx);
            return None;
        }
        if self
            .queued_prompts
            .get(chat_id)
            .is_some_and(|e| e.len() >= MAX_QUEUED_PROMPTS)
        {
            self.reject_draft_toast("Message queue is full (max 16 per chat).", cx);
            return None;
        }
        self.refuse_unknown_access(chat_id, cx).ok()?;
        let mut queued = self.queued_prompt(chat_id, text, plan_mode, images);
        let id = place.unwrap_or(queued.id);
        queued.id = id;
        let waiting = self.queued_prompts.entry(chat_id.to_owned()).or_default();
        waiting.insert(waiting.partition_point(|other| other.id < id), queued);
        cx.notify();
        Some(id)
    }

    pub(in crate::state) fn queued_prompt(
        &mut self,
        chat_id: &str,
        text: String,
        plan_mode: bool,
        images: Vec<(ImageMediaType, Vec<u8>)>,
    ) -> QueuedPrompt {
        self.seed_chat_selection_from_page(chat_id);
        let sel = self.selection_for_chat(chat_id);
        let id = self.next_queue_id;
        self.next_queue_id += 1;
        QueuedPrompt {
            id,
            text,
            plan_mode,
            access_mode: self.turn_access_mode_for(chat_id, plan_mode),
            harness_id: sel.harness_id,
            model_id: sel.model_id,
            effort: sel.effort,
            images,
            steering: false,
            held: false,
        }
    }

    pub fn remove_queued_prompt(&mut self, chat_id: &str, queue_id: u64, cx: &mut Context<Self>) {
        if retain_nonempty(&mut self.queued_prompts, chat_id, |i| i.id != queue_id) {
            cx.notify();
        }
    }
}

use gpui::Context;
use sage_acp_core::split_attached_files;

use crate::state::{
    ComposerAttachment, MAX_ATTACHMENTS, PendingSendSnapshot, QueuedPrompt, WorkbenchState,
};

impl WorkbenchState {
    pub(crate) fn can_edit_queued(&self, chat_id: &str, queued: &QueuedPrompt) -> bool {
        !queued.steering && !self.has_voice_pre_dictation_draft(chat_id)
    }

    pub fn edit_queued_prompt(&mut self, chat_id: &str, queue_id: u64, cx: &mut Context<Self>) {
        let mut waiting = self.queued_prompts_for(chat_id).iter();
        let Some(queued) = waiting
            .find(|queued| queued.id == queue_id && self.can_edit_queued(chat_id, queued))
            .cloned()
        else {
            return;
        };
        if self.pending_image_count(chat_id) + queued.images.len() > MAX_ATTACHMENTS {
            self.reject_draft_toast("Image limit reached (max 8 per message).", cx);
            return;
        }
        let files = split_attached_files(&queued.text).1.len();
        let held = self.attachments_for(chat_id).iter();
        if files + held.filter(|held| held.image_bytes.is_none()).count() > MAX_ATTACHMENTS {
            self.reject_draft_toast("Attachment limit reached (max 8 per message).", cx);
            return;
        }
        let attachments = self.as_attachments(&queued.images);
        self.remove_queued_prompt(chat_id, queue_id, cx);
        self.keep_place_while_edited(chat_id, queue_id);
        if queued.plan_mode {
            self.set_plan_mode(chat_id, true);
        }
        let message = PendingSendSnapshot {
            raw_draft: queued.text,
            attachments,
            chips: Vec::new(),
        };
        self.put_in_message_box(chat_id, message);
        self.request_composer_focus();
        self.save_unsent_work_soon(cx);
    }

    fn keep_place_while_edited(&mut self, chat_id: &str, queue_id: u64) {
        let mut places = std::mem::take(&mut self.async_refresh.unsent.edited_places);
        places.retain(|chat, _| self.holds_unsent_content(chat));
        let place = places.entry(chat_id.to_owned()).or_insert(queue_id);
        *place = queue_id.min(*place);
        self.async_refresh.unsent.edited_places = places;
        self.save_queued_again(chat_id, queue_id);
    }

    pub(in crate::state) fn put_in_message_box(
        &mut self,
        chat_id: &str,
        message: PendingSendSnapshot,
    ) {
        let chat = chat_id.to_owned();
        let (own_text, files) = split_attached_files(&message.raw_draft);
        let mut attached = message.attachments;
        attached.extend(files.into_iter().map(ComposerAttachment::file));
        if !attached.is_empty() {
            let attachments = self.composer_attachments.entry(chat.clone()).or_default();
            attachments.extend(attached);
        }
        if !message.chips.is_empty() {
            let chips = self.composer_context_chips.entry(chat.clone()).or_default();
            chips.extend(message.chips);
        }
        self.merge_restored_draft(chat, own_text);
    }

    pub(in crate::state) fn merge_restored_draft(&mut self, chat_id: String, restore_text: String) {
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
}

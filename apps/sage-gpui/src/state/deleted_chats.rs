use gpui::Context;

use super::{WorkbenchState, composer_chips::drop_chip_thumbnails};

impl WorkbenchState {
    pub fn purge_chat_ephemeral_state(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        self.cancel_dictation_for_chat(chat_id, cx);
        self.discard_pending_send(chat_id);
        self.queued_prompts.remove(chat_id);
        self.chat_selections.remove(chat_id);
        self.composer_attachments.remove(chat_id);
        for mut chip in self
            .composer_context_chips
            .remove(chat_id)
            .into_iter()
            .flatten()
        {
            drop_chip_thumbnails(&mut chip, cx);
        }
        self.restored_drafts.remove(chat_id);
        self.composer_drafts.remove(chat_id);
        self.composer_plan_modes.remove(chat_id);
        self.pinned_requests.remove(chat_id);
        self.html_thumb_cache.purge_chat(chat_id, cx);
        self.prune_chat_from_history(chat_id);
        if self.done_chat_ids.remove(chat_id) {
            let _ = self.runtime.set_chat_done(chat_id, false);
        }
    }

    pub(crate) fn forget_deleted_chats(&mut self, deleted: &[String], cx: &mut Context<Self>) {
        for chat_id in deleted {
            self.purge_chat_ephemeral_state(chat_id, cx);
            self.clear_review_if_chat(chat_id);
        }
        self.undo_archive
            .take_if(|undo| deleted.contains(&undo.chat_id));
        self.reload_bootstrap();
        cx.notify();
    }
}

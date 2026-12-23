use std::time::Duration;

use gpui::Context;

use super::layout::persist;
use super::{DRAFT_CHAT_KEY, WorkbenchState};

const SAVE_DELAY: Duration = Duration::from_millis(500);

impl WorkbenchState {
    pub fn save_unsent_text_soon(&mut self, cx: &mut Context<Self>) {
        if self.async_refresh.unsent_text_save.is_some() {
            return;
        }
        self.async_refresh.unsent_text_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |s, _| s.queue_unsent_text());
        }));
    }

    fn queue_unsent_text(&mut self) {
        if self.async_refresh.unsent_text_save.take().is_some() {
            persist::enqueue_drafts(self.runtime.clone(), self.composer_drafts.clone());
        }
    }

    pub fn flush_pending_saves(&mut self) {
        self.queue_unsent_text();
        persist::flush_for(&self.runtime.browser_profile_dir());
    }

    pub(super) fn holds_unsent_content(&self, chat_key: &str) -> bool {
        self.composer_drafts
            .get(chat_key)
            .is_some_and(|text| !text.trim().is_empty())
            || !self.attachments_for(chat_key).is_empty()
            || !self.context_chips_for(chat_key).is_empty()
    }

    pub(super) fn move_unsent_content_to(&mut self, chat_id: &str, cx: &mut Context<Self>) -> bool {
        let chat = || chat_id.to_owned();
        if let Some(true) = self.composer_plan_modes.remove(DRAFT_CHAT_KEY) {
            self.composer_plan_modes.insert(chat(), true);
        }
        if let Some(text) = self.composer_drafts.remove(DRAFT_CHAT_KEY) {
            self.composer_drafts.insert(chat(), text);
            self.save_unsent_text_soon(cx);
        }
        if let Some(attachments) = self.composer_attachments.remove(DRAFT_CHAT_KEY) {
            self.composer_attachments.insert(chat(), attachments);
        }
        if let Some(chips) = self.composer_context_chips.remove(DRAFT_CHAT_KEY) {
            self.composer_context_chips.insert(chat(), chips);
        }
        let selection = self.chat_selections.remove(DRAFT_CHAT_KEY);
        let moved = selection.is_some();
        if let Some(selection) = selection {
            self.insert_chat_selection(chat(), selection);
        }
        moved
    }
}

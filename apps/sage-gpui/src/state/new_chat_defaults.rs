use gpui::Context;
use sage_core::error::AppResult;
use sage_workbench_store::NewChatDefaults;

use super::WorkbenchState;

impl WorkbenchState {
    pub(crate) fn change_new_chat_defaults(
        &mut self,
        defaults: NewChatDefaults,
        cx: &mut Context<Self>,
    ) -> AppResult<()> {
        let open_chat = self.active_chat_id.clone();
        let key = self.active_chat_key();
        let chosen = self.chat_selections.get(&key);
        let follows = (chosen.is_none()
            || chosen == self.resolve_new_chat_default_selection().as_ref())
            && !self.composer_drafts.contains_key(&key)
            && !self.composer_attachments.contains_key(&key)
            && !self.composer_context_chips.contains_key(&key)
            && open_chat
                .as_deref()
                .is_none_or(|chat| self.is_empty_draft(chat));
        self.runtime.settings().set_new_chat_defaults(defaults)?;
        self.refresh_new_thread_defaults();
        if follows {
            if let Some(chat) = open_chat {
                self.apply_new_chat_defaults_to_chat(&chat, cx);
            } else {
                self.chat_selections.remove(&key);
                self.apply_default_agent_to_active_untouched_draft();
            }
        }
        cx.notify();
        Ok(())
    }
}

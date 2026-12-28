use gpui::Context;
use sage_core::error::AppResult;
use sage_workbench_store::NewChatDefaults;

use super::{ChatComposerSelection, WorkbenchState};

impl WorkbenchState {
    pub(crate) fn change_new_chat_defaults(
        &mut self,
        defaults: NewChatDefaults,
        cx: &mut Context<Self>,
    ) -> AppResult<()> {
        let open_chat = self.active_chat_id.clone();
        let key = self.active_chat_key();
        let empty = open_chat
            .as_deref()
            .is_none_or(|chat| self.is_empty_draft(chat));
        let chosen = self.chat_selections.get(&key);
        let follows = empty
            && chosen.is_none_or(|chosen| self.is_new_chat_default(chosen))
            && !self.composer_drafts.contains_key(&key)
            && !self.composer_attachments.contains_key(&key)
            && !self.composer_context_chips.contains_key(&key);
        let keeps_unsaved = empty && !follows && chosen.is_none();
        self.runtime.settings().set_new_chat_defaults(defaults)?;
        let shown = self.selection_for_chat(&key);
        self.refresh_new_thread_defaults();
        if follows {
            if let Some(chat) = open_chat {
                self.apply_new_chat_defaults_to_chat(&chat, cx);
            } else {
                self.chat_selections.remove(&key);
                self.access_memory.step_downs.remove(&key);
                self.apply_default_agent_to_active_untouched_draft();
            }
        } else if keeps_unsaved {
            self.remember_shown_default(&key);
            self.insert_chat_selection(key, shown);
        }
        cx.notify();
        Ok(())
    }

    fn is_new_chat_default(&self, chosen: &ChatComposerSelection) -> bool {
        self.resolve_new_chat_default_selection()
            .is_some_and(|default| {
                *chosen
                    == ChatComposerSelection {
                        model_id: default.model_id.filter(|_| chosen.model_id.is_some()),
                        ..default
                    }
            })
    }
}

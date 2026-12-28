use crate::state::{ChatComposerSelection, DRAFT_CHAT_KEY, WorkbenchState};

#[derive(Clone)]
pub(in crate::state) struct UnsentAgent {
    pub(in crate::state) selection: ChatComposerSelection,
    pub(in crate::state) is_access_unpicked: bool,
}

impl WorkbenchState {
    pub(in crate::state) fn shown_agent(&self, chat_key: &str) -> UnsentAgent {
        let selection = self.selection_for_chat(chat_key);
        UnsentAgent {
            is_access_unpicked: self.is_access_unpicked(chat_key, &selection),
            selection,
        }
    }

    pub(in crate::state) fn unsent_agent(&self, chat_key: &str) -> Option<UnsentAgent> {
        let is_kept = self.chat_selections.contains_key(chat_key);
        is_kept.then(|| self.shown_agent(chat_key))
    }

    pub(in crate::state) fn move_draft_agent_to(&mut self, chat_id: &str) -> bool {
        let Some(agent) = self.unsent_agent(DRAFT_CHAT_KEY) else {
            return false;
        };
        self.chat_selections.remove(DRAFT_CHAT_KEY);
        self.carry_access_step_down(DRAFT_CHAT_KEY, chat_id);
        self.restore_unsent_agent(chat_id, agent);
        true
    }

    pub(in crate::state) fn restore_unsent_agent(&mut self, chat_key: &str, agent: UnsentAgent) {
        let unpicked = agent
            .selection
            .access_mode
            .filter(|_| agent.is_access_unpicked);
        self.insert_chat_selection(chat_key.to_owned(), agent.selection);
        self.access_memory.unpicked.remove(chat_key);
        if let Some(mode) = unpicked {
            self.remember_unpicked(chat_key, mode);
        }
    }
}

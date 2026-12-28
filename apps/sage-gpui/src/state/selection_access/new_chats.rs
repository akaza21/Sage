use gpui::Context;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::AppResult;

use crate::state::composer::resolve_harness_access_mode;
use crate::state::new_thread::UnsentAgent;
use crate::state::{
    ChatComposerSelection, DRAFT_CHAT_KEY, NEW_THREAD_KEY, WorkbenchState, is_unsent_key,
};

impl WorkbenchState {
    pub(in crate::state) fn new_chat_access(&self, harness_id: &str) -> Option<SessionAccessMode> {
        let saved = self.runtime.settings().new_chat_access(harness_id);
        let saved = saved.ok().flatten()?;
        let harness = self.harnesses.iter().find(|h| h.id == harness_id);
        let admitted = harness.map_or(&[][..], |h| &h.access_modes);
        let mode = resolve_harness_access_mode(admitted, Some(saved), false);
        Some(self.clamp_access_mode_for_host(self.active_host_id(), mode))
    }

    pub(super) fn default_access_of(
        &self,
        current: &ChatComposerSelection,
    ) -> Option<SessionAccessMode> {
        self.new_chat_access(current.harness_id.as_deref()?)
    }

    pub(in crate::state) fn is_access_unpicked(
        &self,
        chat_key: &str,
        current: &ChatComposerSelection,
    ) -> bool {
        let is_new = is_unsent_key(chat_key) || self.is_unstarted_draft_chat(chat_key);
        is_new
            && (current.access_mode.is_none()
                || !self.chat_selections.contains_key(chat_key)
                || current.access_mode.as_ref() == self.access_memory.unpicked.get(chat_key))
    }

    pub(in crate::state) fn remember_shown_default(&mut self, chat_key: &str) {
        if !self.chat_selections.contains_key(chat_key)
            && let Some(mode) = self.selection_for_chat(chat_key).access_mode
        {
            self.remember_unpicked(chat_key, mode);
        }
    }

    pub(in crate::state) fn remember_unpicked(&mut self, chat_key: &str, mode: SessionAccessMode) {
        let kept = &self.chat_selections;
        let unpicked = &mut self.access_memory.unpicked;
        unpicked.retain(|key, _| kept.contains_key(key));
        unpicked.insert(chat_key.to_owned(), mode);
    }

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

    pub(in crate::state) fn access_of_next_agent(
        &mut self,
        chat_key: &str,
        current: &ChatComposerSelection,
        agent: &str,
    ) -> Option<SessionAccessMode> {
        let mode = self.new_chat_access(agent)?;
        if !self.is_access_unpicked(chat_key, current) {
            return None;
        }
        self.access_memory.step_downs.remove(chat_key);
        self.remember_unpicked(chat_key, mode);
        Some(mode)
    }

    pub fn change_new_chat_access(
        &mut self,
        harness_id: &str,
        mode: SessionAccessMode,
        cx: &mut Context<Self>,
    ) -> AppResult<()> {
        let mut following = vec![self.active_chat_key(), NEW_THREAD_KEY.to_owned()];
        following.retain(|key| {
            self.chat_selections.get(key).is_some_and(|current| {
                current.harness_id.as_deref() == Some(harness_id)
                    && (is_unsent_key(key) || !self.holds_unsent_content(key))
                    && self.is_access_unpicked(key, current)
            })
        });
        self.runtime
            .settings()
            .set_new_chat_access(harness_id, mode)?;
        let access = self.new_chat_access(harness_id);
        let own_agent = self.new_thread.own_agent.clone();
        for key in following {
            self.select_access_mode_for_chat(&key, access, cx);
            if let Some(mode) = access {
                self.remember_unpicked(&key, mode);
            }
        }
        self.new_thread.own_agent = own_agent.map(|mut own| {
            if own.is_access_unpicked && own.selection.harness_id.as_deref() == Some(harness_id) {
                own.selection.access_mode = access;
            }
            own
        });
        self.apply_default_agent_to_active_untouched_draft();
        self.refresh_new_thread_defaults();
        cx.notify();
        Ok(())
    }
}

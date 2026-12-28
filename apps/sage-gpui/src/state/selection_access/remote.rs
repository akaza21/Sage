//! Saves the access of a chat on the computer that runs it, one change at a time.

use gpui::{AppContext as _, Context};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_service::access_rank;
use sage_core::error::AppResult;
use sage_host_protocol::id::HostId;

use super::asks_when_forgotten;
use crate::state::WorkbenchState;

#[derive(Clone)]
pub(super) struct AccessChange {
    pub(super) host_id: HostId,
    pub(super) project_id: String,
    pub(super) binding_id: Option<String>,
    pub(super) mode: SessionAccessMode,
    pub(super) before: Option<SessionAccessMode>,
}

impl WorkbenchState {
    pub(in crate::state) fn is_remote_access_unknown(&self, chat_id: &str) -> bool {
        self.host_id_for_chat(chat_id).is_remote()
            && (self.chat_selections.get(chat_id)).is_none_or(|it| it.access_mode.is_none())
            && self.runtime.remote_chat_access(chat_id).is_none()
            && !self.chat_pages.contains_key(chat_id)
    }

    pub(in crate::state) fn refuse_unknown_access(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.is_remote_access_unknown(chat_id) {
            return Ok(());
        }
        let host_id = self.host_id_for_chat(chat_id);
        let message = if self.is_host_connected(&host_id) {
            "This chat is still loading. Send again in a moment.".to_owned()
        } else {
            let computer = self.host_display_name(&host_id);
            format!("{computer} is not connected, so this chat could not load yet.")
        };
        self.reject_draft_toast(&message, cx);
        Err(message)
    }

    pub(in crate::state) fn adopt_remote_access(&mut self, chat_id: &str) {
        let known = self.runtime.remote_chat_access(chat_id);
        let mode = known.and_then(|access| access.mode).or_else(|| {
            let page = self.chat_pages.get(chat_id)?;
            let harness = self.harness_for_chat(chat_id)?;
            let is_used = !page.page.turns.as_slice().is_empty();
            asks_when_forgotten(harness.binding_id.as_deref().filter(|_| is_used)?)
        });
        if let Some(mode) = mode
            && self.host_id_for_chat(chat_id).is_remote()
            && !self.access_memory.saving.contains_key(chat_id)
            && let Some(selection) = self.chat_selections.get_mut(chat_id)
            && selection.access_mode.is_none()
        {
            selection.access_mode = Some(mode);
            if self.active_chat_id.as_deref() == Some(chat_id) {
                self.selected_access_mode = Some(mode);
            }
        }
    }

    pub(super) fn save_remote_access(
        &mut self,
        chat_id: &str,
        mut change: AccessChange,
        cx: &mut Context<Self>,
    ) {
        if let Some(next) = self.access_memory.saving.get_mut(chat_id) {
            *next = Some(change);
            return;
        }
        let chat_id = chat_id.to_owned();
        self.access_memory.saving.insert(chat_id.clone(), None);
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let (runtime, chat, sent) = (runtime.clone(), chat_id.clone(), change.clone());
                let saved = cx.background_spawn(async move {
                    let binding = sent.binding_id.as_deref();
                    let (host_id, project) = (sent.host_id, &sent.project_id);
                    runtime.save_remote_access_mode(host_id, project, &chat, binding, sent.mode)
                });
                let saved = saved.await;
                let next = this.update(cx, |state, cx| {
                    state.finish_remote_access(&chat_id, &change, saved, cx)
                });
                let Ok(Some(next)) = next else {
                    return;
                };
                change = next;
            }
        })
        .detach();
    }

    fn finish_remote_access(
        &mut self,
        chat_id: &str,
        change: &AccessChange,
        saved: AppResult<()>,
        cx: &mut Context<Self>,
    ) -> Option<AccessChange> {
        if let Some(mut next) = self.access_memory.saving.remove(chat_id).flatten() {
            next.before = match saved {
                Ok(()) => Some(change.mode),
                Err(_) => change.before,
            };
            self.access_memory.saving.insert(chat_id.to_owned(), None);
            return Some(next);
        }
        let error = saved.err()?;
        let confirmed = self.runtime.saved_access_mode_for_host(
            change.host_id,
            &change.project_id,
            chat_id,
            change.binding_id.as_deref().unwrap_or_default(),
        );
        let selection = self.chat_selections.get_mut(chat_id);
        if let Some(selection) = selection.filter(|it| it.access_mode == Some(change.mode)) {
            selection.access_mode = confirmed.or(change.before);
            selection.access_before_plan = None;
            let is_default = selection.access_mode.is_none();
            let default = self.effective_access_mode_for(chat_id, false);
            if is_default
                && access_rank(change.mode) < access_rank(default)
                && let Some(selection) = self.chat_selections.get_mut(chat_id)
            {
                selection.access_mode = Some(change.mode);
            }
            self.sync_active_selection_fields();
        }
        self.push_toast(
            format!(
                "Could not change the access there: {}",
                error.public_message()
            ),
            true,
        );
        cx.notify();
        None
    }
}
